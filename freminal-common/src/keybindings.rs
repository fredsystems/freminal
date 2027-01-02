// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Configurable key bindings for Freminal.
//!
//! Provides a data-driven keybinding system that maps keyboard shortcuts to
//! application actions. Users can customize bindings via the `[keybindings]`
//! section in `config.toml`.
//!
//! The keybinding types ([`BindingKey`], [`BindingModifiers`], [`KeyCombo`])
//! are framework-independent. Conversion from GUI framework key types
//! (e.g. `egui::Key`) happens in the binary crate's GUI layer, not here.
//!
//! # Default Bindings
//!
//! [`BindingMap::default()`] produces the set of bindings matching common
//! terminal emulator conventions:
//!
//! | Combo              | Action           |
//! |--------------------|------------------|
//! | `Ctrl+Shift+C`     | Copy             |
//! | `Ctrl+Shift+V`     | Paste            |
//! | `Ctrl+Shift+Alt+V` | Paste (no guard) |
//! | `Ctrl+Shift+T`     | New Tab          |
//! | `Ctrl+Shift+W`     | Close Tab        |
//! | `Ctrl+Shift+,`     | Open Settings    |
//! | `Ctrl+Shift+N`     | New Window       |
//! | `Ctrl+Shift+Q`     | Quit All         |
//! | `Shift+PageUp`     | Scroll Page Up   |
//! | `Shift+PageDown`   | Scroll Page Down |
//!
//! See [`BindingMap::default()`] for the complete list.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::shortcut_setting::ShortcutSetting;

// ---------------------------------------------------------------------------
//  Error types
// ---------------------------------------------------------------------------

/// Errors that can occur when parsing key binding strings.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyBindingError {
    /// The key name was not recognized.
    #[error("unknown key: \"{0}\"")]
    UnknownKey(String),

    /// The action name was not recognized.
    #[error("unknown action: \"{0}\"")]
    UnknownAction(String),

    /// A modifier name was not recognized.
    #[error("unknown modifier: \"{0}\"")]
    UnknownModifier(String),

    /// The key combo string was empty.
    #[error("empty key combo string")]
    EmptyCombo,

    /// A list of combos held `"none"` or `""`.
    #[error("a list holds only key combinations; for no shortcut write [] or \"none\"")]
    NoneInList,
}

// ---------------------------------------------------------------------------
//  BindingKey
// ---------------------------------------------------------------------------

/// A keyboard key that can be part of a binding.
///
/// This is Freminal's own key representation, independent of any GUI framework.
/// Conversion from framework-specific key types (e.g. `egui::Key`) happens in
/// the GUI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BindingKey {
    // Letters
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,

    // Numbers (top row)
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,

    // Function keys
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,

    // Navigation
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,

    // Editing
    Insert,
    Delete,
    Backspace,

    // Whitespace / control
    Tab,
    Enter,
    Space,
    Escape,

    // Symbols
    Plus,
    Minus,
    Equals,
    Comma,
    Period,
    Semicolon,
    Colon,
    Slash,
    Backslash,
    OpenBracket,
    CloseBracket,
    Backtick,
    Quote,
    /// The pipe character `|` (Shift+Backslash on US keyboards).
    Pipe,
}

impl BindingKey {
    /// Returns `true` if this key produces a printable character that would
    /// be consumed by normal text entry (letters A–Z and digits 0–9).
    ///
    /// Used by the keybinding recorder to reject `Shift+letter` combos
    /// (which would hijack uppercase typing) — alphanumeric keys require
    /// at least Ctrl or Alt as a modifier for bindings.
    #[must_use]
    pub const fn is_alphanumeric(self) -> bool {
        matches!(
            self,
            Self::A
                | Self::B
                | Self::C
                | Self::D
                | Self::E
                | Self::F
                | Self::G
                | Self::H
                | Self::I
                | Self::J
                | Self::K
                | Self::L
                | Self::M
                | Self::N
                | Self::O
                | Self::P
                | Self::Q
                | Self::R
                | Self::S
                | Self::T
                | Self::U
                | Self::V
                | Self::W
                | Self::X
                | Self::Y
                | Self::Z
                | Self::Num0
                | Self::Num1
                | Self::Num2
                | Self::Num3
                | Self::Num4
                | Self::Num5
                | Self::Num6
                | Self::Num7
                | Self::Num8
                | Self::Num9
        )
    }

    /// Returns the canonical display name for this key.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Num0 => "0",
            Self::Num1 => "1",
            Self::Num2 => "2",
            Self::Num3 => "3",
            Self::Num4 => "4",
            Self::Num5 => "5",
            Self::Num6 => "6",
            Self::Num7 => "7",
            Self::Num8 => "8",
            Self::Num9 => "9",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::ArrowUp => "Up",
            Self::ArrowDown => "Down",
            Self::ArrowLeft => "Left",
            Self::ArrowRight => "Right",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Insert => "Insert",
            Self::Delete => "Delete",
            Self::Backspace => "Backspace",
            Self::Tab => "Tab",
            Self::Enter => "Enter",
            Self::Space => "Space",
            Self::Escape => "Escape",
            Self::Plus => "Plus",
            Self::Minus => "Minus",
            Self::Equals => "Equals",
            Self::Comma => "Comma",
            Self::Period => "Period",
            Self::Semicolon => "Semicolon",
            Self::Colon => "Colon",
            Self::Slash => "Slash",
            Self::Backslash => "Backslash",
            Self::OpenBracket => "OpenBracket",
            Self::CloseBracket => "CloseBracket",
            Self::Backtick => "Backtick",
            Self::Quote => "Quote",
            Self::Pipe => "Pipe",
        }
    }
}

impl fmt::Display for BindingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for BindingKey {
    type Err = KeyBindingError;

    /// Parse a key name (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`KeyBindingError::UnknownKey`] if the string does not match
    /// any known key name.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "a" => Ok(Self::A),
            "b" => Ok(Self::B),
            "c" => Ok(Self::C),
            "d" => Ok(Self::D),
            "e" => Ok(Self::E),
            "f" => Ok(Self::F),
            "g" => Ok(Self::G),
            "h" => Ok(Self::H),
            "i" => Ok(Self::I),
            "j" => Ok(Self::J),
            "k" => Ok(Self::K),
            "l" => Ok(Self::L),
            "m" => Ok(Self::M),
            "n" => Ok(Self::N),
            "o" => Ok(Self::O),
            "p" => Ok(Self::P),
            "q" => Ok(Self::Q),
            "r" => Ok(Self::R),
            "s" => Ok(Self::S),
            "t" => Ok(Self::T),
            "u" => Ok(Self::U),
            "v" => Ok(Self::V),
            "w" => Ok(Self::W),
            "x" => Ok(Self::X),
            "y" => Ok(Self::Y),
            "z" => Ok(Self::Z),
            "0" => Ok(Self::Num0),
            "1" => Ok(Self::Num1),
            "2" => Ok(Self::Num2),
            "3" => Ok(Self::Num3),
            "4" => Ok(Self::Num4),
            "5" => Ok(Self::Num5),
            "6" => Ok(Self::Num6),
            "7" => Ok(Self::Num7),
            "8" => Ok(Self::Num8),
            "9" => Ok(Self::Num9),
            "f1" => Ok(Self::F1),
            "f2" => Ok(Self::F2),
            "f3" => Ok(Self::F3),
            "f4" => Ok(Self::F4),
            "f5" => Ok(Self::F5),
            "f6" => Ok(Self::F6),
            "f7" => Ok(Self::F7),
            "f8" => Ok(Self::F8),
            "f9" => Ok(Self::F9),
            "f10" => Ok(Self::F10),
            "f11" => Ok(Self::F11),
            "f12" => Ok(Self::F12),
            "up" | "arrowup" => Ok(Self::ArrowUp),
            "down" | "arrowdown" => Ok(Self::ArrowDown),
            "left" | "arrowleft" => Ok(Self::ArrowLeft),
            "right" | "arrowright" => Ok(Self::ArrowRight),
            "home" => Ok(Self::Home),
            "end" => Ok(Self::End),
            "pageup" => Ok(Self::PageUp),
            "pagedown" => Ok(Self::PageDown),
            "insert" => Ok(Self::Insert),
            "delete" => Ok(Self::Delete),
            "backspace" => Ok(Self::Backspace),
            "tab" => Ok(Self::Tab),
            "enter" | "return" => Ok(Self::Enter),
            "space" => Ok(Self::Space),
            "escape" | "esc" => Ok(Self::Escape),
            "plus" | "+" => Ok(Self::Plus),
            "minus" | "-" => Ok(Self::Minus),
            "equals" | "=" => Ok(Self::Equals),
            "comma" | "," => Ok(Self::Comma),
            "period" | "." => Ok(Self::Period),
            "semicolon" | ";" => Ok(Self::Semicolon),
            "colon" | ":" => Ok(Self::Colon),
            "slash" | "/" => Ok(Self::Slash),
            "backslash" | "\\" => Ok(Self::Backslash),
            "openbracket" | "[" => Ok(Self::OpenBracket),
            "closebracket" | "]" => Ok(Self::CloseBracket),
            "backtick" | "`" => Ok(Self::Backtick),
            "quote" | "'" => Ok(Self::Quote),
            "pipe" | "|" => Ok(Self::Pipe),
            other => Err(KeyBindingError::UnknownKey(other.to_string())),
        }
    }
}

// ---------------------------------------------------------------------------
//  BindingModifiers
// ---------------------------------------------------------------------------

/// Modifier keys for a key binding.
///
/// Framework-independent representation. Conversion from `egui::Modifiers`
/// (or any other framework type) happens in the GUI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct BindingModifiers {
    /// The Ctrl key (or Cmd on macOS, at the GUI layer's discretion).
    pub ctrl: bool,
    /// The Shift key.
    pub shift: bool,
    /// The Alt key (Option on macOS).
    pub alt: bool,
}

impl BindingModifiers {
    /// No modifiers held.
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
    };

    /// Ctrl only.
    pub const CTRL: Self = Self {
        ctrl: true,
        shift: false,
        alt: false,
    };

    /// Shift only.
    pub const SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: false,
    };

    /// Ctrl + Shift.
    pub const CTRL_SHIFT: Self = Self {
        ctrl: true,
        shift: true,
        alt: false,
    };

    /// Alt only.
    pub const ALT: Self = Self {
        ctrl: false,
        shift: false,
        alt: true,
    };

    /// Ctrl + Alt.
    pub const CTRL_ALT: Self = Self {
        ctrl: true,
        shift: false,
        alt: true,
    };

    /// Ctrl + Shift + Alt.
    pub const CTRL_SHIFT_ALT: Self = Self {
        ctrl: true,
        shift: true,
        alt: true,
    };
}

impl fmt::Display for BindingModifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
//  KeyCombo
// ---------------------------------------------------------------------------

/// A key combination: a key plus zero or more modifiers.
///
/// Used as the lookup key in the binding map. Displayed and parsed in the
/// format `"Ctrl+Shift+T"`, `"Alt+F4"`, `"Escape"`, etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyCombo {
    /// The primary key.
    pub key: BindingKey,
    /// Active modifier keys.
    pub modifiers: BindingModifiers,
}

impl KeyCombo {
    /// Create a new key combo from a key and modifiers.
    #[must_use]
    pub const fn new(key: BindingKey, modifiers: BindingModifiers) -> Self {
        Self { key, modifiers }
    }

    /// Create a key combo with no modifiers.
    #[must_use]
    pub const fn bare(key: BindingKey) -> Self {
        Self {
            key,
            modifiers: BindingModifiers::NONE,
        }
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.modifiers, self.key)
    }
}

impl KeyCombo {
    /// Format this combo using platform-canonical modifier symbols.
    ///
    /// On macOS: `⌘` (Ctrl mapped to Command), `⌥` (Option/Alt), `⇧` (Shift).
    /// On Linux/Windows: `Ctrl+`, `Shift+`, `Alt+`.
    ///
    /// Note: On macOS, Ctrl in bindings maps to `⌘` (Command) since that is
    /// the platform's primary modifier. True Control (`⌃`) is not currently
    /// representable in the binding model.
    #[must_use]
    pub fn display_platform(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        if cfg!(target_os = "macos") {
            // macOS: use symbols, Ctrl→⌘, Alt→⌥, Shift→⇧
            if self.modifiers.ctrl {
                s.push('\u{2318}'); // ⌘
            }
            if self.modifiers.alt {
                s.push('\u{2325}'); // ⌥
            }
            if self.modifiers.shift {
                s.push('\u{21E7}'); // ⇧
            }
            let _ = write!(s, "{}", self.key);
        } else {
            let _ = write!(s, "{}{}", self.modifiers, self.key);
        }
        s
    }
}

impl FromStr for KeyCombo {
    type Err = KeyBindingError;

    /// Parse a key combo string like `"Ctrl+Shift+T"` or `"Escape"`.
    ///
    /// The last `+`-separated segment is the key; all preceding segments are
    /// modifiers. Matching is case-insensitive.
    ///
    /// # Errors
    ///
    /// Returns [`KeyBindingError::EmptyCombo`] if the string is empty,
    /// [`KeyBindingError::UnknownModifier`] for unrecognized modifier names,
    /// or [`KeyBindingError::UnknownKey`] for unrecognized key names.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.is_empty() {
            return Err(KeyBindingError::EmptyCombo);
        }

        let parts: Vec<&str> = s.split('+').collect();
        if parts.is_empty() {
            return Err(KeyBindingError::EmptyCombo);
        }

        // The last `+`-separated segment is the key; all preceding segments
        // are modifiers.
        //
        // Edge case: the key itself can be literal `+` (`BindingKey::Plus`).
        // When `+` is the key the string ends with `+`, producing an empty
        // trailing part after `split('+')`.  Examples:
        //
        //   "+"        → ["", ""]      → modifiers=[], key="+"
        //   "Ctrl+"    → ["Ctrl", ""]  → modifiers=["Ctrl"], key="+"
        //   "Ctrl++"   → ["Ctrl", "", ""] → modifiers=["Ctrl"], key="+"
        //
        // We detect this by checking whether the last part is empty (i.e.
        // the string ended with `+`).  When it is, the key is `"+"` and
        // the modifier parts are everything *before* the last separator
        // that was consumed as the key delimiter.  `rsplit_once('+')` on
        // the string *without the trailing `+`* gives us the modifier
        // prefix cleanly.
        let (modifier_parts_str, key_str) = if parts.last() == Some(&"") {
            // String ended with "+": the key is Plus.
            // Strip the trailing "+" (the key), then the remainder before it
            // is the modifier prefix (possibly empty, possibly "Ctrl+",
            // "Ctrl+Shift+", etc.).
            let without_key = &s[..s.len() - 1]; // remove trailing '+'
            // If there is another trailing '+', it was the separator between
            // the last modifier and the key — strip it too.
            let prefix = without_key.strip_suffix('+').unwrap_or(without_key);
            (prefix, "+")
        } else {
            // Normal case: last segment is a named key.
            let (mods, key) = parts.split_at(parts.len() - 1);
            let mod_str = if mods.is_empty() {
                ""
            } else {
                // Rejoin just the modifier parts.  Safe because `s` started
                // as `"Mod1+Mod2+…+Key"` and we only need the part before
                // the last `+`.
                &s[..s.len() - key[0].len() - 1]
            };
            (mod_str, key[0])
        };

        let modifier_tokens: Vec<&str> = if modifier_parts_str.is_empty() {
            Vec::new()
        } else {
            modifier_parts_str.split('+').collect()
        };

        let mut modifiers = BindingModifiers::NONE;
        for modifier in &modifier_tokens {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => modifiers.ctrl = true,
                "shift" => modifiers.shift = true,
                "alt" | "option" | "opt" => modifiers.alt = true,
                other => return Err(KeyBindingError::UnknownModifier(other.to_string())),
            }
        }

        let key = BindingKey::from_str(key_str)?;
        Ok(Self { key, modifiers })
    }
}

// ---------------------------------------------------------------------------
//  KeyAction
// ---------------------------------------------------------------------------

/// An application-level action that can be triggered by a key binding.
///
/// Every user-facing keyboard shortcut in Freminal maps to one of these
/// variants. The dispatch layer in the GUI checks incoming key events
/// against the [`BindingMap`] and executes the corresponding action.
///
/// Variants are grouped by feature area. Future features add new variants
/// here and register default bindings in [`BindingMap::default()`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
// Every variant serialises as `name()`, the form configuration files use. serde's
// `snake_case` leaves a digit attached to the word before it (`switch_to_tab1`),
// so the numbered variants carry an explicit `rename` to `name()` and an `alias`
// for the form earlier versions wrote.
pub enum KeyAction {
    // -- Tab actions --------------------------------------------------------
    /// Create a new tab.
    NewTab,
    /// Open a list of the presets and start a new tab with the one chosen.
    ///
    /// The list shows the `[presets.<name>]` tables of the config. Type to
    /// filter by name, use Up/Down to move the highlight, and press Enter or
    /// click a preset to open the tab. Escape closes the list without opening
    /// anything. The tab starts in the focused pane's directory, and the
    /// preset's command, if it has one, is typed into its shell.
    ///
    /// Default binding: `Ctrl+Shift+Alt+T`.
    NewTabWithPreset,
    /// Open a list of the presets and give the focused pane the one chosen.
    ///
    /// The list works like the one that opens a new tab with a preset, with a
    /// "No preset" row first. The pane's theme, bell and ligatures change at
    /// once. The program running in it is left alone: nothing is started or
    /// typed, and its shell, environment and command stay as they were.
    ///
    /// Default binding: `Ctrl+Shift+Alt+P`.
    SwitchPreset,
    /// Close the active tab.
    CloseTab,
    /// Switch to the next tab.
    NextTab,
    /// Switch to the previous tab.
    PrevTab,
    /// Switch to tab 1.
    #[serde(rename = "switch_to_tab_1", alias = "switch_to_tab1")]
    SwitchToTab1,
    /// Switch to tab 2.
    #[serde(rename = "switch_to_tab_2", alias = "switch_to_tab2")]
    SwitchToTab2,
    /// Switch to tab 3.
    #[serde(rename = "switch_to_tab_3", alias = "switch_to_tab3")]
    SwitchToTab3,
    /// Switch to tab 4.
    #[serde(rename = "switch_to_tab_4", alias = "switch_to_tab4")]
    SwitchToTab4,
    /// Switch to tab 5.
    #[serde(rename = "switch_to_tab_5", alias = "switch_to_tab5")]
    SwitchToTab5,
    /// Switch to tab 6.
    #[serde(rename = "switch_to_tab_6", alias = "switch_to_tab6")]
    SwitchToTab6,
    /// Switch to tab 7.
    #[serde(rename = "switch_to_tab_7", alias = "switch_to_tab7")]
    SwitchToTab7,
    /// Switch to tab 8.
    #[serde(rename = "switch_to_tab_8", alias = "switch_to_tab8")]
    SwitchToTab8,
    /// Switch to tab 9.
    #[serde(rename = "switch_to_tab_9", alias = "switch_to_tab9")]
    SwitchToTab9,
    /// Move the active tab one position to the left.
    MoveTabLeft,
    /// Move the active tab one position to the right.
    MoveTabRight,
    /// Rename the active tab.
    RenameTab,
    /// Put the active tab in a new group and open the group editor.
    AddTabToNewGroup,
    /// Take the active tab out of its group.
    RemoveTabFromGroup,
    /// Collapse the active tab's group (a collapsed group is expanded from its chip).
    ToggleTabGroupCollapsed,

    // -- Clipboard / selection ----------------------------------------------
    /// Copy the current selection to the system clipboard.
    Copy,
    /// Paste the system clipboard contents into the terminal.
    Paste,
    /// Paste the system clipboard contents directly, bypassing the smart
    /// paste guard's confirmation dialog.
    PasteUnsafe,
    /// Select all visible terminal content.
    SelectAll,

    // -- Search -------------------------------------------------------------
    /// Open the search overlay.
    OpenSearch,
    /// Navigate to the next search match.
    SearchNext,
    /// Navigate to the previous search match.
    SearchPrev,
    /// Jump to the previous command prompt boundary (OSC 133).
    PrevCommand,
    /// Jump to the next command prompt boundary (OSC 133).
    NextCommand,

    // -- Font zoom ----------------------------------------------------------
    /// Increase font size.
    ZoomIn,
    /// Decrease font size.
    ZoomOut,
    /// Reset font size to the configured default.
    ZoomReset,

    // -- UI -----------------------------------------------------------------
    /// Toggle the menu bar visibility for this session.
    ///
    /// The toggle is not written to `config.toml`; `ui.hide_menu_bar` there
    /// still decides the menu bar's state at the next launch, and saving the
    /// Settings window does not save the toggled state. Changing the "Hide
    /// Menu Bar" setting (in Settings, or by reloading a changed config file)
    /// replaces the toggled state with the setting.
    ToggleMenuBar,
    /// Open the settings modal.
    OpenSettings,
    /// Open a new OS window with an initial tab.
    NewWindow,
    /// Close every open OS window, ending the process.
    ///
    /// Unlike closing windows one at a time (including via the per-window
    /// "Quit" menu item, which only closes the OS window it was invoked
    /// from), `QuitAll` snapshots the complete multi-window session
    /// topology once, before any window is torn down, then closes each
    /// window through the normal close-guard path (so a running foreground
    /// command in any pane still prompts). This exists because closing
    /// windows individually made only the last-closed window's topology
    /// survive into the auto-saved session.
    ///
    /// Default binding: `Ctrl+Shift+Q`.
    QuitAll,

    // -- Scrollback ---------------------------------------------------------
    /// Scroll up by one page.
    ScrollPageUp,
    /// Scroll down by one page.
    ScrollPageDown,
    /// Scroll to the top of the scrollback buffer.
    ScrollToTop,
    /// Scroll to the bottom (live terminal output).
    ScrollToBottom,
    /// Scroll up by one line.
    ScrollLineUp,
    /// Scroll down by one line.
    ScrollLineDown,
    /// Erase the scrollback history, keeping the text on the screen.
    ///
    /// Erases the same history as the `CSI 3 J` escape sequence, and like it
    /// removes placed images, including those on the screen. The screen's text
    /// stays, except that a large sized-text (`OSC 66`) block reaching from the
    /// history onto the screen is erased whole. Useful for cleaning up a
    /// session's accumulated history without clearing the current prompt
    /// context.
    ClearScrollback,
    /// Reset the focused pane's terminal state to its power-on defaults.
    ///
    /// Equivalent to the child sending `ESC c` (RIS): every mode, charset,
    /// margin and screen is reset, including the input-reporting modes a
    /// dead program can leave behind (mouse tracking, focus reporting,
    /// kitty keyboard flags). The recovery action for a pane that prints
    /// escape-sequence garbage at the shell prompt. Nothing is sent to the
    /// application.
    ResetTerminal,
    /// Toggle the folded/collapsed state of the OSC 133 command block
    /// containing the cursor.
    ///
    /// Only applies to completed blocks (those with a recorded end row).
    /// Running commands cannot be folded. Folding hides every row from the
    /// command's start row through its end row inclusive; the prompt line
    /// itself remains visible. Clicking the placeholder row produced by a
    /// folded block unfolds it.
    ///
    /// Unbound by default to avoid conflicting with `OpenSearch`
    /// (`Ctrl+Shift+F`). Users who want a fold shortcut should add a binding
    /// in `[keybindings]`.
    FoldPreviousCommand,
    /// Fold every completed OSC 133 command block in the current pane.
    ///
    /// Running blocks are skipped. Unbound by default.
    FoldAll,
    /// Unfold every folded OSC 133 command block in the current pane.
    UnfoldAll,
    /// Copy the output of the most recently completed OSC 133 command
    /// block to the clipboard.
    ///
    /// "Output" is the row range `[output_start_row, end_row]` — i.e.
    /// the text the command produced after the C marker fired, up to and
    /// including the row where D was received. Running blocks (no
    /// `end_row`) and blocks missing `output_start_row` are skipped.
    ///
    /// Default binding: `Ctrl+Shift+Y`. When `command_blocks.enabled`
    /// is `false` the action is a no-op.
    CopyLastCommandOutput,
    /// Copy the output of the OSC 133 command block containing the
    /// right-clicked or cursor row.
    ///
    /// Unbound by default; surfaced primarily via the right-click
    /// context menu entry "Copy Command Output". Users who want a
    /// keybinding for it should add one in `[keybindings]`. When
    /// `command_blocks.enabled` is `false` the action is a no-op.
    CopyCommandOutputAtCursor,
    /// Start or stop recording the current session to a `.frec` file.
    ///
    /// Toggle-on captures the current topology (all windows, tabs, pane
    /// trees) into the recording header, then streams events from that
    /// moment forward. Toggle-off finalises the file and releases the
    /// writer thread. The file is written to the `recordings` folder in the
    /// config directory (`~/.config/freminal/recordings/` on Linux) and named
    /// `freminal-<secs>.frec`, where `<secs>` is the start time in seconds
    /// since the Unix epoch.
    ToggleRecording,
    /// Open the Quick Command History palette for the focused pane.
    ///
    /// The palette presents a fuzzy-searchable view over (a) the user's
    /// shell history file (bash / zsh / fish), loaded once at pane spawn
    /// time and capped at 1000 entries, and (b) the live OSC 133 command
    /// blocks captured during the current session.  Selecting an entry
    /// sends the command text to the pane as keyboard input (it does NOT
    /// auto-execute — the user reviews and presses Enter themselves).
    ///
    /// Default binding: `Ctrl+Shift+M`.  Deliberately NOT `Ctrl+R`
    /// (collides with the shell's reverse-i-search), NOT `Ctrl+Shift+R`
    /// (taken by `toggle_recording`), NOT `Ctrl+Shift+P` (the command
    /// palette).
    ShowCommandHistory,
    /// Open the command palette, a searchable list of the actions with the
    /// shortcut of each.
    ///
    /// Type to filter, Up and Down to move, Enter to run, Escape to close.
    /// Many actions that would do nothing at the moment are greyed out, though
    /// Freminal cannot always tell. The palette acts on the pane that had
    /// focus when it opened, and closes if that pane loses focus or something
    /// else takes the keyboard.
    ///
    /// Default binding: `Ctrl+Shift+P`.
    OpenCommandPalette,
    /// Pick a link, or other text worth copying, off the screen by typing its
    /// label.
    ///
    /// Links, IP addresses, hashes and numbers on the focused pane's screen
    /// get a two-letter label each. Type a label to copy what it marks. To
    /// open a link instead, hold Shift for the second letter: the address is
    /// always shown first, and `Enter` opens it. `Escape`, a mouse click or
    /// the mouse wheel leaves the mode.
    ///
    /// Default binding: `Ctrl+Shift+E`.
    EnterHintsMode,
    /// Turn font ligatures on or off in the focused pane.
    ///
    /// The choice lasts for the session and is not saved. It is dropped when
    /// applying Settings or reloading the config changes that pane's ligature
    /// setting, and when Switch Preset is used on the pane.
    ///
    /// No default binding. Users who want a shortcut should add one in
    /// `[keybindings]`.
    ToggleLigatures,

    // -- Pane management ---------------------------------------------------
    /// Split the focused pane vertically (left | right, vertical divider).
    SplitVertical,
    /// Split the focused pane horizontally (top / bottom, horizontal divider).
    SplitHorizontal,
    /// Close the focused pane (last pane closes the tab).
    ClosePane,
    /// Resolve the close-on-running-command guard dialog as "Force Close",
    /// bypassing the running-command check. No-op when no dialog is open.
    ForceClose,
    /// Move focus to the pane to the left.
    FocusPaneLeft,
    /// Move focus to the pane below.
    FocusPaneDown,
    /// Move focus to the pane above.
    FocusPaneUp,
    /// Move focus to the pane to the right.
    FocusPaneRight,
    /// Grow the focused pane leftward (shrink right neighbor).
    ResizePaneLeft,
    /// Grow the focused pane downward (shrink top neighbor).
    ResizePaneDown,
    /// Grow the focused pane upward (shrink bottom neighbor).
    ResizePaneUp,
    /// Grow the focused pane rightward (shrink left neighbor).
    ResizePaneRight,
    /// Move the focused pane one step to the left.
    ///
    /// It swaps places with the pane beside it, moves in among the panes
    /// there, or becomes a column of its own. The moved pane keeps focus. A pane
    /// that already fills the whole left edge of the tab, a tab's only pane
    /// and a zoomed pane stay where they are.
    MovePaneLeft,
    /// Move the focused pane one step down.
    ///
    /// It swaps places with the pane below it, moves in among the panes
    /// there, or becomes a row of its own. The moved pane keeps focus. A pane
    /// that already fills the whole bottom edge of the tab, a tab's only pane
    /// and a zoomed pane stay where they are.
    MovePaneDown,
    /// Move the focused pane one step up.
    ///
    /// It swaps places with the pane above it, moves in among the panes
    /// there, or becomes a row of its own. The moved pane keeps focus. A pane
    /// that already fills the whole top edge of the tab, a tab's only pane
    /// and a zoomed pane stay where they are.
    MovePaneUp,
    /// Move the focused pane one step to the right.
    ///
    /// It swaps places with the pane beside it, moves in among the panes
    /// there, or becomes a column of its own. The moved pane keeps focus. A pane
    /// that already fills the whole right edge of the tab, a tab's only pane
    /// and a zoomed pane stay where they are.
    MovePaneRight,
    /// Stack the focused pane with the pane next to it.
    ///
    /// Two panes side by side end up one above the other, and two panes one
    /// above the other end up side by side. The neighbor is the one to the
    /// right or below, or the one before when there is none. A pane stacked
    /// onto an area already divided between several panes takes half of it.
    /// The moved pane keeps focus. A tab's only pane and a zoomed pane stay
    /// where they are.
    StackPaneWithNeighbor,
    /// Toggle zoom on the focused pane (full-tab or restore).
    ZoomPane,
    /// Toggle broadcasting keyboard input to every pane in the active tab.
    ///
    /// When on, each `InputEvent::Key` payload directed at the focused pane
    /// is also fanned out to every other leaf pane in the tab.  Mouse
    /// events, resize events, and per-pane window commands are never
    /// broadcast.  The toggle is per-tab and defaults to off.
    ///
    /// Default binding: `Ctrl+Shift+I` (mnemonic: "Input to all panes").
    ToggleBroadcastInput,

    // -- Layout actions ---------------------------------------------------
    /// Open the layout picker to load a saved layout.
    ///
    /// The picker lists the same layouts as the Layouts menu, and works
    /// whether or not the menu bar is shown. Type to filter by name, use
    /// Up/Down to move the highlight, and press Enter or click a layout to
    /// load it. Escape closes the picker without loading anything. Loading
    /// replaces the window's tabs and panes, as choosing a layout from the
    /// Layouts menu does.
    ///
    /// No default binding.
    LoadLayout,
    /// Save every open window as a layout.
    ///
    /// Asks for a name first, as Save Layout in the Layouts menu does.
    ///
    /// No default binding.
    SaveLayout,

    // -- Configuration ---------------------------------------------------
    /// Reload the config files startup read and apply every change live.
    ///
    /// The reload reads the files startup loaded, in the same order: the
    /// `--config` file when one was given, otherwise the system, user and
    /// `FREMINAL_CONFIG` files that existed then.  When startup loaded no
    /// file, the menu entry is disabled and a key bound to this action shows
    /// an error toast explaining the no-op.  Parse errors
    /// are logged and surfaced as error toasts; the currently-live
    /// configuration is preserved on failure.
    ReloadConfig,
}

impl KeyAction {
    /// Returns the canonical `snake_case` name for this action.
    ///
    /// This is also the serde serialization format and the TOML config key.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NewTab => "new_tab",
            Self::NewTabWithPreset => "new_tab_with_preset",
            Self::SwitchPreset => "switch_preset",
            Self::CloseTab => "close_tab",
            Self::NextTab => "next_tab",
            Self::PrevTab => "prev_tab",
            Self::SwitchToTab1 => "switch_to_tab_1",
            Self::SwitchToTab2 => "switch_to_tab_2",
            Self::SwitchToTab3 => "switch_to_tab_3",
            Self::SwitchToTab4 => "switch_to_tab_4",
            Self::SwitchToTab5 => "switch_to_tab_5",
            Self::SwitchToTab6 => "switch_to_tab_6",
            Self::SwitchToTab7 => "switch_to_tab_7",
            Self::SwitchToTab8 => "switch_to_tab_8",
            Self::SwitchToTab9 => "switch_to_tab_9",
            Self::MoveTabLeft => "move_tab_left",
            Self::MoveTabRight => "move_tab_right",
            Self::RenameTab => "rename_tab",
            Self::AddTabToNewGroup => "add_tab_to_new_group",
            Self::RemoveTabFromGroup => "remove_tab_from_group",
            Self::ToggleTabGroupCollapsed => "toggle_tab_group_collapsed",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::PasteUnsafe => "paste_unsafe",
            Self::SelectAll => "select_all",
            Self::OpenSearch => "open_search",
            Self::SearchNext => "search_next",
            Self::SearchPrev => "search_prev",
            Self::PrevCommand => "prev_command",
            Self::NextCommand => "next_command",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomReset => "zoom_reset",
            Self::ToggleMenuBar => "toggle_menu_bar",
            Self::OpenSettings => "open_settings",
            Self::NewWindow => "new_window",
            Self::QuitAll => "quit_all",
            Self::ScrollPageUp => "scroll_page_up",
            Self::ScrollPageDown => "scroll_page_down",
            Self::ScrollToTop => "scroll_to_top",
            Self::ScrollToBottom => "scroll_to_bottom",
            Self::ScrollLineUp => "scroll_line_up",
            Self::ScrollLineDown => "scroll_line_down",
            Self::ClearScrollback => "clear_scrollback",
            Self::ResetTerminal => "reset_terminal",
            Self::FoldPreviousCommand => "fold_previous_command",
            Self::FoldAll => "fold_all",
            Self::UnfoldAll => "unfold_all",
            Self::CopyLastCommandOutput => "copy_last_command_output",
            Self::CopyCommandOutputAtCursor => "copy_command_output_at_cursor",
            Self::ToggleRecording => "toggle_recording",
            Self::ShowCommandHistory => "show_command_history",
            Self::OpenCommandPalette => "open_command_palette",
            Self::EnterHintsMode => "enter_hints_mode",
            Self::ToggleLigatures => "toggle_ligatures",
            Self::SplitVertical => "split_vertical",
            Self::SplitHorizontal => "split_horizontal",
            Self::ClosePane => "close_pane",
            Self::ForceClose => "force_close",
            Self::FocusPaneLeft => "focus_pane_left",
            Self::FocusPaneDown => "focus_pane_down",
            Self::FocusPaneUp => "focus_pane_up",
            Self::FocusPaneRight => "focus_pane_right",
            Self::ResizePaneLeft => "resize_pane_left",
            Self::ResizePaneDown => "resize_pane_down",
            Self::ResizePaneUp => "resize_pane_up",
            Self::ResizePaneRight => "resize_pane_right",
            Self::MovePaneLeft => "move_pane_left",
            Self::MovePaneDown => "move_pane_down",
            Self::MovePaneUp => "move_pane_up",
            Self::MovePaneRight => "move_pane_right",
            Self::StackPaneWithNeighbor => "stack_pane_with_neighbor",
            Self::ZoomPane => "zoom_pane",
            Self::ToggleBroadcastInput => "toggle_broadcast_input",
            Self::LoadLayout => "load_layout",
            Self::SaveLayout => "save_layout",
            Self::ReloadConfig => "reload_config",
        }
    }

    /// Returns a human-friendly label for display in the Settings UI.
    ///
    /// Unlike [`name()`](Self::name), which returns the `snake_case` config
    /// key, this returns a title-cased string with spaces (e.g. "New Tab",
    /// "Scroll Page Up", "Switch to Tab 1").
    #[must_use]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::NewTab => "New Tab",
            Self::NewTabWithPreset => "New Tab with Preset",
            Self::SwitchPreset => "Switch Preset",
            Self::CloseTab => "Close Tab",
            Self::NextTab => "Next Tab",
            Self::PrevTab => "Previous Tab",
            Self::SwitchToTab1 => "Switch to Tab 1",
            Self::SwitchToTab2 => "Switch to Tab 2",
            Self::SwitchToTab3 => "Switch to Tab 3",
            Self::SwitchToTab4 => "Switch to Tab 4",
            Self::SwitchToTab5 => "Switch to Tab 5",
            Self::SwitchToTab6 => "Switch to Tab 6",
            Self::SwitchToTab7 => "Switch to Tab 7",
            Self::SwitchToTab8 => "Switch to Tab 8",
            Self::SwitchToTab9 => "Switch to Tab 9",
            Self::MoveTabLeft => "Move Tab Left",
            Self::MoveTabRight => "Move Tab Right",
            Self::RenameTab => "Rename Tab",
            Self::AddTabToNewGroup => "Add Tab to New Group",
            Self::RemoveTabFromGroup => "Remove Tab from Group",
            Self::ToggleTabGroupCollapsed => "Collapse Tab's Group",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::PasteUnsafe => "Paste (no confirmation)",
            Self::SelectAll => "Select All",
            Self::OpenSearch => "Open Search",
            Self::SearchNext => "Search Next",
            Self::SearchPrev => "Search Previous",
            Self::PrevCommand => "Previous Command",
            Self::NextCommand => "Next Command",
            Self::ZoomIn => "Zoom In",
            Self::ZoomOut => "Zoom Out",
            Self::ZoomReset => "Zoom Reset",
            Self::ToggleMenuBar => "Toggle Menu Bar",
            Self::OpenSettings => "Open Settings",
            Self::NewWindow => "New Window",
            Self::QuitAll => "Quit All",
            Self::ScrollPageUp => "Scroll Page Up",
            Self::ScrollPageDown => "Scroll Page Down",
            Self::ScrollToTop => "Scroll to Top",
            Self::ScrollToBottom => "Scroll to Bottom",
            Self::ScrollLineUp => "Scroll Line Up",
            Self::ScrollLineDown => "Scroll Line Down",
            Self::ClearScrollback => "Clear Scrollback",
            Self::ResetTerminal => "Reset Terminal",
            Self::FoldPreviousCommand => "Fold Previous Command",
            Self::FoldAll => "Fold All Commands",
            Self::UnfoldAll => "Unfold All Commands",
            Self::CopyLastCommandOutput => "Copy Last Command Output",
            Self::CopyCommandOutputAtCursor => "Copy Command Output at Cursor",
            Self::ToggleRecording => "Toggle Recording",
            Self::ShowCommandHistory => "Show Command History",
            Self::OpenCommandPalette => "Command Palette",
            Self::EnterHintsMode => "Hints Mode",
            Self::ToggleLigatures => "Toggle Ligatures",
            Self::SplitVertical => "Split Vertical",
            Self::SplitHorizontal => "Split Horizontal",
            Self::ClosePane => "Close Pane",
            Self::ForceClose => "Force Close",
            Self::FocusPaneLeft => "Focus Pane Left",
            Self::FocusPaneDown => "Focus Pane Down",
            Self::FocusPaneUp => "Focus Pane Up",
            Self::FocusPaneRight => "Focus Pane Right",
            Self::ResizePaneLeft => "Resize Pane Left",
            Self::ResizePaneDown => "Resize Pane Down",
            Self::ResizePaneUp => "Resize Pane Up",
            Self::ResizePaneRight => "Resize Pane Right",
            Self::MovePaneLeft => "Move Pane Left",
            Self::MovePaneDown => "Move Pane Down",
            Self::MovePaneUp => "Move Pane Up",
            Self::MovePaneRight => "Move Pane Right",
            Self::StackPaneWithNeighbor => "Stack Pane with Neighbor",
            Self::ZoomPane => "Zoom Pane",
            Self::ToggleBroadcastInput => "Toggle Broadcast Input",
            Self::LoadLayout => "Load Layout",
            Self::SaveLayout => "Save Layout",
            Self::ReloadConfig => "Reload Config",
        }
    }

    /// All defined actions, in declaration order.
    ///
    /// Useful for iterating over all actions in the settings UI or for
    /// generating documentation.
    pub const ALL: &[Self] = &[
        Self::NewTab,
        Self::NewTabWithPreset,
        Self::SwitchPreset,
        Self::CloseTab,
        Self::NextTab,
        Self::PrevTab,
        Self::SwitchToTab1,
        Self::SwitchToTab2,
        Self::SwitchToTab3,
        Self::SwitchToTab4,
        Self::SwitchToTab5,
        Self::SwitchToTab6,
        Self::SwitchToTab7,
        Self::SwitchToTab8,
        Self::SwitchToTab9,
        Self::MoveTabLeft,
        Self::MoveTabRight,
        Self::RenameTab,
        Self::AddTabToNewGroup,
        Self::RemoveTabFromGroup,
        Self::ToggleTabGroupCollapsed,
        Self::Copy,
        Self::Paste,
        Self::PasteUnsafe,
        Self::SelectAll,
        Self::OpenSearch,
        Self::SearchNext,
        Self::SearchPrev,
        Self::PrevCommand,
        Self::NextCommand,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::ToggleMenuBar,
        Self::OpenSettings,
        Self::NewWindow,
        Self::QuitAll,
        Self::ScrollPageUp,
        Self::ScrollPageDown,
        Self::ScrollToTop,
        Self::ScrollToBottom,
        Self::ScrollLineUp,
        Self::ScrollLineDown,
        Self::ClearScrollback,
        Self::ResetTerminal,
        Self::FoldPreviousCommand,
        Self::FoldAll,
        Self::UnfoldAll,
        Self::CopyLastCommandOutput,
        Self::CopyCommandOutputAtCursor,
        Self::ToggleRecording,
        Self::ShowCommandHistory,
        Self::OpenCommandPalette,
        Self::EnterHintsMode,
        Self::ToggleLigatures,
        Self::SplitVertical,
        Self::SplitHorizontal,
        Self::ClosePane,
        Self::ForceClose,
        Self::FocusPaneLeft,
        Self::FocusPaneDown,
        Self::FocusPaneUp,
        Self::FocusPaneRight,
        Self::ResizePaneLeft,
        Self::ResizePaneDown,
        Self::ResizePaneUp,
        Self::ResizePaneRight,
        Self::MovePaneLeft,
        Self::MovePaneDown,
        Self::MovePaneUp,
        Self::MovePaneRight,
        Self::StackPaneWithNeighbor,
        Self::ZoomPane,
        Self::ToggleBroadcastInput,
        Self::LoadLayout,
        Self::SaveLayout,
        Self::ReloadConfig,
    ];
}

impl fmt::Display for KeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for KeyAction {
    type Err = KeyBindingError;

    /// Parse an action name (case-insensitive, underscore-separated).
    ///
    /// # Errors
    ///
    /// Returns [`KeyBindingError::UnknownAction`] if the string does not match
    /// any known action name.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "new_tab" => Ok(Self::NewTab),
            "new_tab_with_preset" => Ok(Self::NewTabWithPreset),
            "switch_preset" => Ok(Self::SwitchPreset),
            "close_tab" => Ok(Self::CloseTab),
            "next_tab" => Ok(Self::NextTab),
            "prev_tab" => Ok(Self::PrevTab),
            "switch_to_tab_1" => Ok(Self::SwitchToTab1),
            "switch_to_tab_2" => Ok(Self::SwitchToTab2),
            "switch_to_tab_3" => Ok(Self::SwitchToTab3),
            "switch_to_tab_4" => Ok(Self::SwitchToTab4),
            "switch_to_tab_5" => Ok(Self::SwitchToTab5),
            "switch_to_tab_6" => Ok(Self::SwitchToTab6),
            "switch_to_tab_7" => Ok(Self::SwitchToTab7),
            "switch_to_tab_8" => Ok(Self::SwitchToTab8),
            "switch_to_tab_9" => Ok(Self::SwitchToTab9),
            "move_tab_left" => Ok(Self::MoveTabLeft),
            "move_tab_right" => Ok(Self::MoveTabRight),
            "rename_tab" => Ok(Self::RenameTab),
            "add_tab_to_new_group" => Ok(Self::AddTabToNewGroup),
            "remove_tab_from_group" => Ok(Self::RemoveTabFromGroup),
            "toggle_tab_group_collapsed" => Ok(Self::ToggleTabGroupCollapsed),
            "copy" => Ok(Self::Copy),
            "paste" => Ok(Self::Paste),
            "paste_unsafe" => Ok(Self::PasteUnsafe),
            "select_all" => Ok(Self::SelectAll),
            "open_search" => Ok(Self::OpenSearch),
            "search_next" => Ok(Self::SearchNext),
            "search_prev" => Ok(Self::SearchPrev),
            "prev_command" => Ok(Self::PrevCommand),
            "next_command" => Ok(Self::NextCommand),
            "zoom_in" => Ok(Self::ZoomIn),
            "zoom_out" => Ok(Self::ZoomOut),
            "zoom_reset" => Ok(Self::ZoomReset),
            "toggle_menu_bar" => Ok(Self::ToggleMenuBar),
            "open_settings" => Ok(Self::OpenSettings),
            "new_window" => Ok(Self::NewWindow),
            "quit_all" => Ok(Self::QuitAll),
            "scroll_page_up" => Ok(Self::ScrollPageUp),
            "scroll_page_down" => Ok(Self::ScrollPageDown),
            "scroll_to_top" => Ok(Self::ScrollToTop),
            "scroll_to_bottom" => Ok(Self::ScrollToBottom),
            "scroll_line_up" => Ok(Self::ScrollLineUp),
            "scroll_line_down" => Ok(Self::ScrollLineDown),
            "clear_scrollback" => Ok(Self::ClearScrollback),
            "reset_terminal" => Ok(Self::ResetTerminal),
            "fold_previous_command" => Ok(Self::FoldPreviousCommand),
            "fold_all" => Ok(Self::FoldAll),
            "unfold_all" => Ok(Self::UnfoldAll),
            "copy_last_command_output" => Ok(Self::CopyLastCommandOutput),
            "copy_command_output_at_cursor" => Ok(Self::CopyCommandOutputAtCursor),
            "toggle_recording" => Ok(Self::ToggleRecording),
            "show_command_history" => Ok(Self::ShowCommandHistory),
            "open_command_palette" => Ok(Self::OpenCommandPalette),
            "enter_hints_mode" => Ok(Self::EnterHintsMode),
            "toggle_ligatures" => Ok(Self::ToggleLigatures),
            "split_vertical" => Ok(Self::SplitVertical),
            "split_horizontal" => Ok(Self::SplitHorizontal),
            "close_pane" => Ok(Self::ClosePane),
            "force_close" => Ok(Self::ForceClose),
            "focus_pane_left" => Ok(Self::FocusPaneLeft),
            "focus_pane_down" => Ok(Self::FocusPaneDown),
            "focus_pane_up" => Ok(Self::FocusPaneUp),
            "focus_pane_right" => Ok(Self::FocusPaneRight),
            "resize_pane_left" => Ok(Self::ResizePaneLeft),
            "resize_pane_down" => Ok(Self::ResizePaneDown),
            "resize_pane_up" => Ok(Self::ResizePaneUp),
            "resize_pane_right" => Ok(Self::ResizePaneRight),
            "move_pane_left" => Ok(Self::MovePaneLeft),
            "move_pane_down" => Ok(Self::MovePaneDown),
            "move_pane_up" => Ok(Self::MovePaneUp),
            "move_pane_right" => Ok(Self::MovePaneRight),
            "stack_pane_with_neighbor" => Ok(Self::StackPaneWithNeighbor),
            "zoom_pane" => Ok(Self::ZoomPane),
            "toggle_broadcast_input" => Ok(Self::ToggleBroadcastInput),
            "load_layout" => Ok(Self::LoadLayout),
            "save_layout" => Ok(Self::SaveLayout),
            "reload_config" => Ok(Self::ReloadConfig),
            other => Err(KeyBindingError::UnknownAction(other.to_string())),
        }
    }
}

// ---------------------------------------------------------------------------
//  BindingMap
// ---------------------------------------------------------------------------

/// The set of key bindings mapping key combos to application actions.
///
/// A single combo maps to exactly one action. Multiple combos may map to the
/// same action (e.g. both `Ctrl+=` and `Ctrl+Plus` can trigger `ZoomIn`).
///
/// The [`Default`] implementation produces the standard set of bindings
/// matching common terminal emulator conventions.
#[derive(Debug, Clone)]
pub struct BindingMap {
    /// Primary lookup: key combo → action.
    combo_to_action: HashMap<KeyCombo, KeyAction>,
}

impl BindingMap {
    /// Create an empty binding map with no bindings.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            combo_to_action: HashMap::new(),
        }
    }

    /// Look up the action bound to a key combo.
    #[must_use]
    pub fn lookup(&self, combo: &KeyCombo) -> Option<KeyAction> {
        self.combo_to_action.get(combo).copied()
    }

    /// Find the smallest combo bound to a given action, if any.
    ///
    /// When multiple combos are bound to the same action, the combo with the
    /// smallest `Ord` value is returned, ensuring deterministic display even
    /// though the underlying map is a `HashMap`.
    #[must_use]
    pub fn combo_for(&self, action: KeyAction) -> Option<KeyCombo> {
        self.combo_to_action
            .iter()
            .filter(|(_, a)| **a == action)
            .map(|(combo, _)| *combo)
            .min()
    }

    /// Find all combos bound to a given action, sorted for deterministic output.
    #[must_use]
    pub fn all_combos_for(&self, action: KeyAction) -> Vec<KeyCombo> {
        let mut combos: Vec<KeyCombo> = self
            .combo_to_action
            .iter()
            .filter(|(_, a)| **a == action)
            .map(|(combo, _)| *combo)
            .collect();
        combos.sort();
        combos
    }

    /// Bind a key combo to an action.
    ///
    /// If the combo was already bound to a different action, the previous
    /// action is returned.
    pub fn bind(&mut self, combo: KeyCombo, action: KeyAction) -> Option<KeyAction> {
        self.combo_to_action.insert(combo, action)
    }

    /// Remove the binding for a specific key combo.
    ///
    /// Returns the action that was bound to the combo, if any.
    pub fn unbind_combo(&mut self, combo: &KeyCombo) -> Option<KeyAction> {
        self.combo_to_action.remove(combo)
    }

    /// Remove all bindings for a specific action.
    ///
    /// Returns the combos that were bound to the action.
    pub fn unbind_action(&mut self, action: KeyAction) -> Vec<KeyCombo> {
        let combos: Vec<KeyCombo> = self
            .combo_to_action
            .iter()
            .filter(|(_, a)| **a == action)
            .map(|(combo, _)| *combo)
            .collect();

        for combo in &combos {
            self.combo_to_action.remove(combo);
        }

        combos
    }

    /// Iterate over all bindings as `(combo, action)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&KeyCombo, &KeyAction)> {
        self.combo_to_action.iter()
    }

    /// Returns the number of bindings in the map.
    #[must_use]
    pub fn len(&self) -> usize {
        self.combo_to_action.len()
    }

    /// Returns `true` if the map contains no bindings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.combo_to_action.is_empty()
    }

    /// Apply user-specified overrides on top of the current bindings.
    ///
    /// Each entry in `overrides` maps an action name (`snake_case`, any case)
    /// to what [`ShortcutSetting::combos`] reads: a key combo, a list of them,
    /// or nothing. The result depends only on the entries, never on the order
    /// they are read in:
    ///
    /// - A listed action has the combos listed for it and no others. All of
    ///   its previous bindings are dropped.
    /// - An unlisted action loses a combo listed for another action, and keeps
    ///   the rest of its bindings.
    /// - If several listed actions name one combo, the action whose name comes
    ///   first in the alphabet gets it. The others keep the other combos they
    ///   list, and do not fall back to their previous bindings.
    /// - If one action is listed under two spellings, the one spelled as
    ///   [`KeyAction::name`] counts, and otherwise the first in byte order.
    ///
    /// # Errors
    ///
    /// Returns the parse error of the first bad entry in byte order of the
    /// action names as written. The map is then unchanged.
    pub fn apply_overrides(
        &mut self,
        overrides: &HashMap<String, ShortcutSetting>,
    ) -> Result<(), KeyBindingError> {
        let listed = listed_overrides(overrides)?;

        // Every default goes before any binding is made, so that an action
        // cannot drop a combo another listed action has just been given.
        for (action, _) in listed.values() {
            self.unbind_action(*action);
        }
        // Backwards, so that the alphabetically first action binds last and
        // keeps a contended combo.
        for (action, combos) in listed.values().rev() {
            for combo in combos {
                self.bind(*combo, *action);
            }
        }
        Ok(())
    }
}

/// The combos each action named in `overrides` asks for, keyed by canonical
/// action name so that iteration is alphabetical.
///
/// An action written under two spellings has one entry, chosen as
/// [`BindingMap::apply_overrides`] describes.
///
/// # Errors
///
/// Returns the parse error of the first bad entry in byte order of the action
/// names as written.
pub(crate) fn listed_overrides(
    overrides: &HashMap<String, ShortcutSetting>,
) -> Result<BTreeMap<&'static str, (KeyAction, Vec<KeyCombo>)>, KeyBindingError> {
    let written: BTreeMap<&str, &ShortcutSetting> = overrides
        .iter()
        .map(|(name, setting)| (name.as_str(), setting))
        .collect();

    let mut listed: BTreeMap<&'static str, (KeyAction, Vec<KeyCombo>)> = BTreeMap::new();
    for (spelling, setting) in written {
        let action = KeyAction::from_str(spelling)?;
        let combos = setting.combos()?;
        if spelling == action.name() {
            listed.insert(action.name(), (action, combos));
        } else {
            listed.entry(action.name()).or_insert((action, combos));
        }
    }
    Ok(listed)
}

/// Register the standard tab-management bindings (new, close, next, prev, switch 1–9).
fn register_tab_bindings(map: &mut BindingMap) {
    map.bind(
        KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT),
        KeyAction::NewTab,
    );
    // One modifier beyond `NewTab`: the same new tab, chosen from a list.
    map.bind(
        KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::NewTabWithPreset,
    );
    // The same modifiers, `P` for preset: the focused pane takes one instead.
    map.bind(
        KeyCombo::new(BindingKey::P, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::SwitchPreset,
    );
    // Note: Ctrl+Shift+W is now ClosePane (registered in register_pane_bindings).
    // CloseTab has no default binding but can be configured by the user.
    map.bind(
        KeyCombo::new(BindingKey::Tab, BindingModifiers::CTRL),
        KeyAction::NextTab,
    );
    map.bind(
        KeyCombo::new(BindingKey::Tab, BindingModifiers::CTRL_SHIFT),
        KeyAction::PrevTab,
    );

    // Switch to tab N via Ctrl+Shift+<digit>.
    let digit_actions = [
        (BindingKey::Num1, KeyAction::SwitchToTab1),
        (BindingKey::Num2, KeyAction::SwitchToTab2),
        (BindingKey::Num3, KeyAction::SwitchToTab3),
        (BindingKey::Num4, KeyAction::SwitchToTab4),
        (BindingKey::Num5, KeyAction::SwitchToTab5),
        (BindingKey::Num6, KeyAction::SwitchToTab6),
        (BindingKey::Num7, KeyAction::SwitchToTab7),
        (BindingKey::Num8, KeyAction::SwitchToTab8),
        (BindingKey::Num9, KeyAction::SwitchToTab9),
    ];
    for (key, action) in digit_actions {
        map.bind(KeyCombo::new(key, BindingModifiers::CTRL_SHIFT), action);
    }

    // Broadcast keyboard input to every pane in the active tab.
    // Ctrl+Shift+I is free on all platforms (mnemonic: "Input to all panes").
    map.bind(
        KeyCombo::new(BindingKey::I, BindingModifiers::CTRL_SHIFT),
        KeyAction::ToggleBroadcastInput,
    );
}

/// Register clipboard, zoom, UI, and scrollback bindings.
fn register_misc_bindings(map: &mut BindingMap) {
    // -- Clipboard / selection --
    map.bind(
        KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT),
        KeyAction::Copy,
    );
    map.bind(
        KeyCombo::new(BindingKey::V, BindingModifiers::CTRL_SHIFT),
        KeyAction::Paste,
    );
    // Paste bypassing the smart paste guard's confirmation dialog.
    // Ctrl+Shift+Alt+V is one modifier beyond the normal Paste combo so the
    // "unsafe" variant is deliberate and not fat-fingered.
    map.bind(
        KeyCombo::new(BindingKey::V, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::PasteUnsafe,
    );
    // Copy the last completed command's output (OSC 133 D-bounded region).
    // Ctrl+Shift+Y is free on all platforms — bash readline binds Ctrl+Y to
    // yank but only without Shift. Mnemonic: "Y is for Yank a command's
    // output to the clipboard".
    map.bind(
        KeyCombo::new(BindingKey::Y, BindingModifiers::CTRL_SHIFT),
        KeyAction::CopyLastCommandOutput,
    );

    // -- Font zoom --
    // Ctrl+= is the primary zoom-in binding (= is next to - on US keyboards).
    // Ctrl+Plus is an alias (Shift+= on US keyboards produces +).
    map.bind(
        KeyCombo::new(BindingKey::Equals, BindingModifiers::CTRL),
        KeyAction::ZoomIn,
    );
    map.bind(
        KeyCombo::new(BindingKey::Plus, BindingModifiers::CTRL),
        KeyAction::ZoomIn,
    );
    map.bind(
        KeyCombo::new(BindingKey::Minus, BindingModifiers::CTRL),
        KeyAction::ZoomOut,
    );
    map.bind(
        KeyCombo::new(BindingKey::Num0, BindingModifiers::CTRL),
        KeyAction::ZoomReset,
    );

    // -- UI --
    map.bind(
        KeyCombo::new(BindingKey::Comma, BindingModifiers::CTRL_SHIFT),
        KeyAction::OpenSettings,
    );

    // -- Search --
    map.bind(
        KeyCombo::new(BindingKey::F, BindingModifiers::CTRL_SHIFT),
        KeyAction::OpenSearch,
    );
    map.bind(
        KeyCombo::new(BindingKey::ArrowUp, BindingModifiers::CTRL_SHIFT),
        KeyAction::PrevCommand,
    );
    map.bind(
        KeyCombo::new(BindingKey::ArrowDown, BindingModifiers::CTRL_SHIFT),
        KeyAction::NextCommand,
    );

    // -- Scrollback --
    // Shift+PageUp/Down is the standard terminal scrollback shortcut.
    map.bind(
        KeyCombo::new(BindingKey::PageUp, BindingModifiers::SHIFT),
        KeyAction::ScrollPageUp,
    );
    map.bind(
        KeyCombo::new(BindingKey::PageDown, BindingModifiers::SHIFT),
        KeyAction::ScrollPageDown,
    );
    map.bind(
        KeyCombo::new(BindingKey::Home, BindingModifiers::SHIFT),
        KeyAction::ScrollToTop,
    );
    map.bind(
        KeyCombo::new(BindingKey::End, BindingModifiers::SHIFT),
        KeyAction::ScrollToBottom,
    );
    map.bind(
        KeyCombo::new(BindingKey::ArrowUp, BindingModifiers::SHIFT),
        KeyAction::ScrollLineUp,
    );
    map.bind(
        KeyCombo::new(BindingKey::ArrowDown, BindingModifiers::SHIFT),
        KeyAction::ScrollLineDown,
    );

    // Clear the scrollback buffer. The screen's text stays, except a sized-text
    // block reaching from the history onto it, which is erased whole.
    // Ctrl+Shift+Backspace avoids conflicts with readline Ctrl+K (kill-EOL)
    // and the Ctrl+Shift+{H,J,K,L} pane-focus grid. Users can rebind via
    // the [keybindings] config section.
    map.bind(
        KeyCombo::new(BindingKey::Backspace, BindingModifiers::CTRL_SHIFT),
        KeyAction::ClearScrollback,
    );

    // Reset the focused pane's terminal state (RIS). Ctrl+Shift+Delete is
    // free on every platform, sits next to ClearScrollback's Backspace, and
    // is the combination kitty uses for its reset action.
    map.bind(
        KeyCombo::new(BindingKey::Delete, BindingModifiers::CTRL_SHIFT),
        KeyAction::ResetTerminal,
    );

    // Unfold every folded OSC 133 command block in the current pane.
    // `FoldPreviousCommand` and `FoldAll` are intentionally unbound by default
    // — `Ctrl+Shift+F` is already bound to `OpenSearch` and there is no
    // obvious free combo for a one-shot "fold the block at the cursor"
    // action. Users who want one should add a binding in `[keybindings]`.
    map.bind(
        KeyCombo::new(BindingKey::U, BindingModifiers::CTRL_SHIFT),
        KeyAction::UnfoldAll,
    );

    // Toggle session recording on/off. Ctrl+Shift+R is free on all
    // platforms (bash readline Ctrl+R reverse-search uses only Ctrl, no
    // Shift) and is a mnemonic match for "Record". Users can rebind via
    // the [keybindings] config section.
    map.bind(
        KeyCombo::new(BindingKey::R, BindingModifiers::CTRL_SHIFT),
        KeyAction::ToggleRecording,
    );

    // Open the Quick Command History palette. Ctrl+Shift+M is free
    // ("M" for "menu" / "command Memory") and avoids three previously
    // considered conflicts:
    //   - Ctrl+R       — the shell's reverse-i-search.
    //   - Ctrl+Shift+R — already bound to ToggleRecording above.
    //   - Ctrl+Shift+P — reserved for the command palette.
    map.bind(
        KeyCombo::new(BindingKey::M, BindingModifiers::CTRL_SHIFT),
        KeyAction::ShowCommandHistory,
    );

    map.bind(
        KeyCombo::new(BindingKey::P, BindingModifiers::CTRL_SHIFT),
        KeyAction::OpenCommandPalette,
    );

    map.bind(
        KeyCombo::new(BindingKey::E, BindingModifiers::CTRL_SHIFT),
        KeyAction::EnterHintsMode,
    );

    // `ToggleLigatures` stays unbound, like the fold actions above.
}

/// Register built-in multiplexer (split pane) bindings.
fn register_pane_bindings(map: &mut BindingMap) {
    // Split the focused pane with a vertical divider (left | right).
    // Ctrl+Shift+Pipe mirrors the tmux/zellij convention.
    map.bind(
        KeyCombo::new(BindingKey::Pipe, BindingModifiers::CTRL_SHIFT),
        KeyAction::SplitVertical,
    );
    // Split the focused pane with a horizontal divider (top / bottom).
    // Ctrl+Shift+Minus (underscore row) is the natural complement.
    map.bind(
        KeyCombo::new(BindingKey::Minus, BindingModifiers::CTRL_SHIFT),
        KeyAction::SplitHorizontal,
    );
    // Close the focused pane (last pane in tab closes the tab).
    // Replaces the tab-level CloseTab binding on Ctrl+Shift+W.
    map.bind(
        KeyCombo::new(BindingKey::W, BindingModifiers::CTRL_SHIFT),
        KeyAction::ClosePane,
    );

    // Directional navigation (vim-style).
    map.bind(
        KeyCombo::new(BindingKey::H, BindingModifiers::CTRL_SHIFT),
        KeyAction::FocusPaneLeft,
    );
    map.bind(
        KeyCombo::new(BindingKey::J, BindingModifiers::CTRL_SHIFT),
        KeyAction::FocusPaneDown,
    );
    map.bind(
        KeyCombo::new(BindingKey::K, BindingModifiers::CTRL_SHIFT),
        KeyAction::FocusPaneUp,
    );
    map.bind(
        KeyCombo::new(BindingKey::L, BindingModifiers::CTRL_SHIFT),
        KeyAction::FocusPaneRight,
    );

    // Directional resize (vim-style, Ctrl+Alt prefix).
    map.bind(
        KeyCombo::new(BindingKey::H, BindingModifiers::CTRL_ALT),
        KeyAction::ResizePaneLeft,
    );
    map.bind(
        KeyCombo::new(BindingKey::J, BindingModifiers::CTRL_ALT),
        KeyAction::ResizePaneDown,
    );
    map.bind(
        KeyCombo::new(BindingKey::K, BindingModifiers::CTRL_ALT),
        KeyAction::ResizePaneUp,
    );
    map.bind(
        KeyCombo::new(BindingKey::L, BindingModifiers::CTRL_ALT),
        KeyAction::ResizePaneRight,
    );

    // Moving the focused pane: the focus keys with Alt added.
    map.bind(
        KeyCombo::new(BindingKey::H, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::MovePaneLeft,
    );
    map.bind(
        KeyCombo::new(BindingKey::J, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::MovePaneDown,
    );
    map.bind(
        KeyCombo::new(BindingKey::K, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::MovePaneUp,
    );
    map.bind(
        KeyCombo::new(BindingKey::L, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::MovePaneRight,
    );
    map.bind(
        KeyCombo::new(BindingKey::S, BindingModifiers::CTRL_SHIFT_ALT),
        KeyAction::StackPaneWithNeighbor,
    );

    // Zoom toggle.
    map.bind(
        KeyCombo::new(BindingKey::Z, BindingModifiers::CTRL_SHIFT),
        KeyAction::ZoomPane,
    );
}

/// Register window management bindings.
fn register_window_bindings(map: &mut BindingMap) {
    // Open a new OS window (mirrors "New Tab" but at the window level).
    map.bind(
        KeyCombo::new(BindingKey::N, BindingModifiers::CTRL_SHIFT),
        KeyAction::NewWindow,
    );
    // Close every open window and quit the process.
    map.bind(
        KeyCombo::new(BindingKey::Q, BindingModifiers::CTRL_SHIFT),
        KeyAction::QuitAll,
    );
}

/// Register layout management bindings.
const fn register_layout_bindings(_map: &BindingMap) {
    // No default bindings for layout actions — they are available via the
    // menu bar only by default.  Users can bind them in `[keybindings]`.
}

impl Default for BindingMap {
    /// Produce the standard set of key bindings matching common terminal
    /// emulator conventions.
    fn default() -> Self {
        let mut map = Self::empty();
        register_tab_bindings(&mut map);
        register_misc_bindings(&mut map);
        register_pane_bindings(&mut map);
        register_window_bindings(&mut map);
        register_layout_bindings(&map);
        map
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- BindingKey parsing -------------------------------------------------

    #[test]
    fn binding_key_parse_letters() {
        for c in 'a'..='z' {
            let key: BindingKey = c.to_string().parse().expect("letter should parse");
            let upper: BindingKey = c.to_ascii_uppercase().to_string().parse().unwrap();
            assert_eq!(key, upper, "case-insensitive letter parsing");
        }
    }

    #[test]
    fn binding_key_parse_digits() {
        for d in '0'..='9' {
            let _key: BindingKey = d.to_string().parse().expect("digit should parse");
        }
    }

    #[test]
    fn binding_key_parse_function_keys() {
        for n in 1..=12 {
            let s = format!("F{n}");
            let _key: BindingKey = s.parse().expect("function key should parse");
        }
    }

    #[test]
    fn binding_key_parse_navigation() {
        for name in &[
            "Up",
            "Down",
            "Left",
            "Right",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
        ] {
            let _key: BindingKey = name.parse().expect("navigation key should parse");
        }
    }

    #[test]
    fn binding_key_parse_special() {
        for name in &[
            "Tab",
            "Enter",
            "Return",
            "Space",
            "Escape",
            "Esc",
            "Insert",
            "Delete",
            "Backspace",
        ] {
            let _key: BindingKey = name.parse().expect("special key should parse");
        }
    }

    #[test]
    fn binding_key_parse_symbols() {
        for name in &[
            "Plus",
            "+",
            "Minus",
            "-",
            "Equals",
            "=",
            "Comma",
            ",",
            "Period",
            ".",
            "Semicolon",
            ";",
            "Colon",
            ":",
            "Slash",
            "/",
            "Backslash",
            "\\",
            "OpenBracket",
            "[",
            "CloseBracket",
            "]",
            "Backtick",
            "`",
            "Quote",
            "'",
        ] {
            let _key: BindingKey = name.parse().expect("symbol key should parse");
        }
    }

    #[test]
    fn binding_key_parse_unknown_returns_error() {
        let err = "NotAKey".parse::<BindingKey>().unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownKey(_)));
    }

    #[test]
    fn binding_key_display_roundtrip() {
        // Every key's Display output should parse back to the same key.
        let all_keys = [
            BindingKey::A,
            BindingKey::Z,
            BindingKey::Num0,
            BindingKey::Num9,
            BindingKey::F1,
            BindingKey::F12,
            BindingKey::ArrowUp,
            BindingKey::Home,
            BindingKey::Tab,
            BindingKey::Escape,
            BindingKey::Plus,
            BindingKey::Minus,
            BindingKey::Equals,
            BindingKey::Comma,
            BindingKey::Backtick,
        ];
        for key in all_keys {
            let s = key.to_string();
            let parsed: BindingKey = s.parse().unwrap_or_else(|e| {
                panic!("BindingKey::Display output {s:?} should parse back: {e}")
            });
            assert_eq!(key, parsed);
        }
    }

    // -- KeyCombo parsing ---------------------------------------------------

    #[test]
    fn key_combo_parse_bare_key() {
        let combo: KeyCombo = "Escape".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Escape);
        assert_eq!(combo.modifiers, BindingModifiers::NONE);
    }

    #[test]
    fn key_combo_parse_ctrl_shift() {
        let combo: KeyCombo = "Ctrl+Shift+T".parse().unwrap();
        assert_eq!(combo.key, BindingKey::T);
        assert!(combo.modifiers.ctrl);
        assert!(combo.modifiers.shift);
        assert!(!combo.modifiers.alt);
    }

    #[test]
    fn key_combo_parse_alt() {
        let combo: KeyCombo = "Alt+F4".parse().unwrap();
        assert_eq!(combo.key, BindingKey::F4);
        assert!(combo.modifiers.alt);
        assert!(!combo.modifiers.ctrl);
        assert!(!combo.modifiers.shift);
    }

    #[test]
    fn key_combo_parse_case_insensitive() {
        let combo: KeyCombo = "ctrl+shift+c".parse().unwrap();
        assert_eq!(combo.key, BindingKey::C);
        assert!(combo.modifiers.ctrl);
        assert!(combo.modifiers.shift);
    }

    #[test]
    fn key_combo_parse_command_alias() {
        let combo: KeyCombo = "Command+C".parse().unwrap();
        assert_eq!(combo.key, BindingKey::C);
        assert!(combo.modifiers.ctrl);
    }

    #[test]
    fn key_combo_parse_option_alias() {
        let combo: KeyCombo = "Option+Tab".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Tab);
        assert!(combo.modifiers.alt);
    }

    #[test]
    fn key_combo_parse_plus_key() {
        // "Ctrl++" means Ctrl+Plus — trailing "+" is the key
        let combo: KeyCombo = "Ctrl++".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Plus);
        assert!(combo.modifiers.ctrl);
    }

    #[test]
    fn key_combo_parse_ctrl_plus_preserves_modifier() {
        // "Ctrl+" means Ctrl+Plus — the Ctrl modifier must be preserved.
        // Regression test for a bug where "Ctrl+" dropped Ctrl because
        // the modifier_parts slice was empty.
        let combo: KeyCombo = "Ctrl+".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Plus);
        assert!(combo.modifiers.ctrl, "Ctrl modifier must be preserved");
        assert!(!combo.modifiers.shift);
        assert!(!combo.modifiers.alt);
    }

    #[test]
    fn key_combo_parse_bare_plus() {
        // "+" alone is a bare Plus key with no modifiers.
        let combo: KeyCombo = "+".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Plus);
        assert_eq!(combo.modifiers, BindingModifiers::NONE);
    }

    #[test]
    fn key_combo_parse_ctrl_shift_plus() {
        // "Ctrl+Shift++" means Ctrl+Shift+Plus.
        let combo: KeyCombo = "Ctrl+Shift++".parse().unwrap();
        assert_eq!(combo.key, BindingKey::Plus);
        assert!(combo.modifiers.ctrl);
        assert!(combo.modifiers.shift);
    }

    #[test]
    fn key_combo_parse_empty_returns_error() {
        let err = "".parse::<KeyCombo>().unwrap_err();
        assert!(matches!(err, KeyBindingError::EmptyCombo));
    }

    #[test]
    fn key_combo_parse_whitespace_only_returns_error() {
        let err = "  ".parse::<KeyCombo>().unwrap_err();
        assert!(matches!(err, KeyBindingError::EmptyCombo));
    }

    #[test]
    fn key_combo_parse_unknown_modifier() {
        let err = "Super+A".parse::<KeyCombo>().unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownModifier(_)));
    }

    #[test]
    fn key_combo_parse_unknown_key() {
        let err = "Ctrl+FooBar".parse::<KeyCombo>().unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownKey(_)));
    }

    #[test]
    fn key_combo_display_roundtrip() {
        let combos = [
            KeyCombo::bare(BindingKey::Escape),
            KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT),
            KeyCombo::new(BindingKey::F4, BindingModifiers::ALT),
            KeyCombo::new(BindingKey::C, BindingModifiers::CTRL),
            KeyCombo::new(BindingKey::PageUp, BindingModifiers::SHIFT),
            // Plus key combos: exercise the trailing-"+" edge case in FromStr.
            KeyCombo::bare(BindingKey::Plus),
            KeyCombo::new(BindingKey::Plus, BindingModifiers::CTRL),
            KeyCombo::new(BindingKey::Plus, BindingModifiers::CTRL_SHIFT),
        ];
        for combo in combos {
            let s = combo.to_string();
            let parsed: KeyCombo = s.parse().unwrap_or_else(|e| {
                panic!("KeyCombo::Display output {s:?} should parse back: {e}")
            });
            assert_eq!(combo, parsed);
        }
    }

    // -- KeyAction parsing --------------------------------------------------

    #[test]
    fn key_action_parse_all_actions() {
        for action in KeyAction::ALL {
            let s = action.name();
            let parsed: KeyAction = s
                .parse()
                .unwrap_or_else(|e| panic!("KeyAction name {s:?} should parse back: {e}"));
            assert_eq!(*action, parsed);
        }
    }

    #[test]
    fn key_action_parse_case_insensitive() {
        let action: KeyAction = "NEW_TAB".parse().unwrap();
        assert_eq!(action, KeyAction::NewTab);
    }

    #[test]
    fn key_action_parse_unknown_returns_error() {
        let err = "launch_rockets".parse::<KeyAction>().unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownAction(_)));
    }

    #[test]
    fn key_action_all_count() {
        // Ensure ALL contains every variant. If a new variant is added but
        // not added to ALL, this test will fail because the Display/parse
        // roundtrip test above covers ALL, and name() is exhaustive.
        assert_eq!(
            KeyAction::ALL.len(),
            77,
            "KeyAction::ALL should contain all variants"
        );
    }

    // -- BindingMap ----------------------------------------------------------

    #[test]
    fn default_binding_map_is_not_empty() {
        let map = BindingMap::default();
        assert!(!map.is_empty());
    }

    #[test]
    fn default_copy_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::Copy));
    }

    #[test]
    fn default_paste_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::V, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::Paste));
    }

    #[test]
    fn default_paste_unsafe_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::V, BindingModifiers::CTRL_SHIFT_ALT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::PasteUnsafe));
        // The bypass combo must be distinct from the normal Paste combo.
        let paste_combo = KeyCombo::new(BindingKey::V, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&paste_combo), Some(KeyAction::Paste));
    }

    #[test]
    fn paste_unsafe_name_round_trips() {
        assert_eq!(KeyAction::PasteUnsafe.name(), "paste_unsafe");
        assert_eq!(
            "paste_unsafe".parse::<KeyAction>(),
            Ok(KeyAction::PasteUnsafe)
        );
    }

    #[test]
    fn new_tab_with_preset_parses_and_round_trips() {
        let action = KeyAction::NewTabWithPreset;

        assert_eq!(action.name(), "new_tab_with_preset");
        assert_eq!(action.display_label(), "New Tab with Preset");
        assert_eq!(KeyAction::from_str("new_tab_with_preset"), Ok(action));
        assert_eq!(KeyAction::from_str(&action.to_string()), Ok(action));
        assert!(KeyAction::ALL.contains(&action));
    }

    #[test]
    fn new_tab_with_preset_has_its_own_default_combo() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT_ALT);
        let new_tab = KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT);

        assert_eq!(map.lookup(&combo), Some(KeyAction::NewTabWithPreset));
        assert_eq!(map.combo_for(KeyAction::NewTabWithPreset), Some(combo));
        assert_eq!(map.lookup(&new_tab), Some(KeyAction::NewTab));
    }

    #[test]
    fn switch_preset_parses_and_has_its_own_default_combo() {
        let action = KeyAction::SwitchPreset;
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::P, BindingModifiers::CTRL_SHIFT_ALT);

        assert_eq!(action.name(), "switch_preset");
        assert_eq!(action.display_label(), "Switch Preset");
        assert_eq!(KeyAction::from_str("switch_preset"), Ok(action));
        assert!(KeyAction::ALL.contains(&action));
        assert_eq!(map.lookup(&combo), Some(action));
        assert_eq!(map.combo_for(action), Some(combo));
    }

    #[test]
    fn default_new_tab_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::NewTab));
    }

    #[test]
    fn default_toggle_broadcast_input_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::I, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::ToggleBroadcastInput));
    }

    #[test]
    fn toggle_broadcast_input_name_round_trips() {
        assert_eq!(
            KeyAction::ToggleBroadcastInput.name(),
            "toggle_broadcast_input"
        );
        assert_eq!(
            "toggle_broadcast_input".parse::<KeyAction>(),
            Ok(KeyAction::ToggleBroadcastInput)
        );
    }

    #[test]
    fn default_zoom_in_has_two_combos() {
        let map = BindingMap::default();
        let combos = map.all_combos_for(KeyAction::ZoomIn);
        assert_eq!(combos.len(), 2, "ZoomIn should have Ctrl+= and Ctrl+Plus");
    }

    #[test]
    fn default_scroll_page_up_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::PageUp, BindingModifiers::SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::ScrollPageUp));
    }

    #[test]
    fn default_open_settings_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::Comma, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::OpenSettings));
    }

    #[test]
    fn lookup_unbound_combo_returns_none() {
        let map = BindingMap::default();
        let combo = KeyCombo::bare(BindingKey::Z);
        assert_eq!(map.lookup(&combo), None);
    }

    #[test]
    fn combo_for_returns_a_bound_combo() {
        let map = BindingMap::default();
        let combo = map.combo_for(KeyAction::Copy);
        assert!(combo.is_some());
        // Verify the reverse lookup is consistent.
        assert_eq!(map.lookup(&combo.unwrap()), Some(KeyAction::Copy));
    }

    #[test]
    fn combo_for_unbound_action_returns_none() {
        let map = BindingMap::empty();
        assert_eq!(map.combo_for(KeyAction::Copy), None);
    }

    #[test]
    fn bind_overwrites_previous() {
        let mut map = BindingMap::empty();
        let combo = KeyCombo::bare(BindingKey::A);
        map.bind(combo, KeyAction::Copy);
        let prev = map.bind(combo, KeyAction::Paste);
        assert_eq!(prev, Some(KeyAction::Copy));
        assert_eq!(map.lookup(&combo), Some(KeyAction::Paste));
    }

    #[test]
    fn unbind_combo_removes_binding() {
        let mut map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT);
        let removed = map.unbind_combo(&combo);
        assert_eq!(removed, Some(KeyAction::Copy));
        assert_eq!(map.lookup(&combo), None);
    }

    #[test]
    fn unbind_action_removes_all_combos() {
        let mut map = BindingMap::default();
        let removed = map.unbind_action(KeyAction::ZoomIn);
        assert_eq!(removed.len(), 2);
        assert_eq!(map.all_combos_for(KeyAction::ZoomIn), []);
    }

    #[test]
    fn apply_overrides_adds_new_binding() {
        let mut map = BindingMap::empty();
        let mut overrides = HashMap::new();
        overrides.insert("copy".to_string(), one("Ctrl+Shift+C"));
        map.apply_overrides(&overrides).unwrap();
        let combo = KeyCombo::new(BindingKey::C, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::Copy));
    }

    fn one(combo: &str) -> ShortcutSetting {
        ShortcutSetting::One(combo.to_string())
    }

    fn several(combos: &[&str]) -> ShortcutSetting {
        ShortcutSetting::Several(combos.iter().map(|c| (*c).to_string()).collect())
    }

    fn overrides(entries: &[(&str, &str)]) -> HashMap<String, ShortcutSetting> {
        entries
            .iter()
            .map(|(name, combo)| ((*name).to_string(), one(combo)))
            .collect()
    }

    fn applied(entries: &[(&str, &str)]) -> BindingMap {
        let mut map = BindingMap::default();
        map.apply_overrides(&overrides(entries)).unwrap();
        map
    }

    fn combo(text: &str) -> KeyCombo {
        text.parse().unwrap()
    }

    /// Every binding, in a stable order.
    fn bindings(map: &BindingMap) -> Vec<(KeyCombo, &'static str)> {
        let mut all: Vec<_> = map.iter().map(|(c, a)| (*c, a.name())).collect();
        all.sort_unstable();
        all
    }

    /// Apply `entries` through many separately built `HashMap`s, each with its
    /// own random iteration order and each filled in both directions, and
    /// return the bindings, which must not differ between them.
    fn applied_in_any_order(entries: &[(&str, &str)]) -> BindingMap {
        let reversed: Vec<_> = entries.iter().rev().copied().collect();
        let first = applied(entries);
        for _ in 0..64 {
            assert_eq!(bindings(&applied(entries)), bindings(&first));
            assert_eq!(bindings(&applied(&reversed)), bindings(&first));
        }
        first
    }

    #[test]
    fn a_configured_combo_replaces_the_default_of_every_action() {
        let unused = combo("Ctrl+Alt+F12");
        assert_eq!(BindingMap::default().lookup(&unused), None);
        for &action in KeyAction::ALL {
            let map = applied(&[(action.name(), "Ctrl+Alt+F12")]);
            assert_eq!(map.all_combos_for(action), [unused], "{}", action.name());
        }
    }

    #[test]
    fn a_configured_combo_drops_both_zoom_in_defaults() {
        assert_eq!(
            BindingMap::default()
                .all_combos_for(KeyAction::ZoomIn)
                .len(),
            2
        );
        let map = applied(&[("zoom_in", "Ctrl+Alt+F12")]);
        assert_eq!(map.lookup(&combo("Ctrl+Equals")), None);
        assert_eq!(map.lookup(&combo("Ctrl+Plus")), None);
    }

    #[test]
    fn a_moved_default_can_be_given_to_another_listed_action() {
        let map = applied_in_any_order(&[("copy", "Ctrl+Alt+F12"), ("paste", "Ctrl+Shift+C")]);
        assert_eq!(map.all_combos_for(KeyAction::Copy), [combo("Ctrl+Alt+F12")]);
        assert_eq!(
            map.all_combos_for(KeyAction::Paste),
            [combo("Ctrl+Shift+C")]
        );
    }

    #[test]
    fn an_unlisted_action_loses_only_the_combo_taken_from_it() {
        let map = applied(&[("copy", "Ctrl+Plus")]);
        assert_eq!(map.all_combos_for(KeyAction::Copy), [combo("Ctrl+Plus")]);
        assert_eq!(
            map.all_combos_for(KeyAction::ZoomIn),
            [combo("Ctrl+Equals")]
        );
    }

    #[test]
    fn a_contended_combo_goes_to_the_alphabetically_first_action() {
        let map = applied_in_any_order(&[
            ("paste", "Ctrl+Alt+F12"),
            ("new_tab", "Ctrl+Alt+F12"),
            ("close_tab", "Ctrl+Alt+F12"),
        ]);
        assert_eq!(
            map.lookup(&combo("Ctrl+Alt+F12")),
            Some(KeyAction::CloseTab)
        );
        // The losers do not fall back to their defaults.
        assert_eq!(map.all_combos_for(KeyAction::NewTab), []);
        assert_eq!(map.all_combos_for(KeyAction::Paste), []);
    }

    #[test]
    fn the_loser_of_a_contended_combo_keeps_the_others_it_lists() {
        let entries = [
            (
                "paste".to_string(),
                several(&["Ctrl+Alt+F12", "Ctrl+Alt+F11"]),
            ),
            (
                "copy".to_string(),
                several(&["Ctrl+Alt+F12", "Ctrl+Alt+F10"]),
            ),
        ];
        for round in 0..128 {
            let mut entries = entries.to_vec();
            if round % 2 == 0 {
                entries.reverse();
            }
            let mut map = BindingMap::default();
            map.apply_overrides(&entries.into_iter().collect()).unwrap();
            assert_eq!(
                map.all_combos_for(KeyAction::Copy),
                [combo("Ctrl+Alt+F10"), combo("Ctrl+Alt+F12")]
            );
            assert_eq!(
                map.all_combos_for(KeyAction::Paste),
                [combo("Ctrl+Alt+F11")]
            );
        }
    }

    #[test]
    fn a_list_replaces_both_zoom_in_defaults_unless_it_names_them() {
        let mut map = BindingMap::default();
        let listed = several(&["Ctrl+Plus", "Ctrl+Alt+F12"]);
        map.apply_overrides(&HashMap::from([("zoom_in".to_string(), listed)]))
            .unwrap();
        assert_eq!(
            map.all_combos_for(KeyAction::ZoomIn),
            [combo("Ctrl+Alt+F12"), combo("Ctrl+Plus")]
        );
        assert_eq!(map.lookup(&combo("Ctrl+Equals")), None);
    }

    #[test]
    fn an_empty_list_unbinds_the_action() {
        let mut map = BindingMap::default();
        map.apply_overrides(&HashMap::from([("zoom_in".to_string(), several(&[]))]))
            .unwrap();
        assert_eq!(map.all_combos_for(KeyAction::ZoomIn), []);
    }

    #[test]
    fn the_canonical_spelling_of_an_action_counts_over_another() {
        let map = applied_in_any_order(&[("Copy", "Ctrl+Alt+F11"), ("copy", "Ctrl+Alt+F12")]);
        assert_eq!(map.all_combos_for(KeyAction::Copy), [combo("Ctrl+Alt+F12")]);
    }

    #[test]
    fn with_no_canonical_spelling_the_first_in_byte_order_counts() {
        let map = applied_in_any_order(&[("Copy", "Ctrl+Alt+F11"), ("COPY", "Ctrl+Alt+F12")]);
        assert_eq!(map.all_combos_for(KeyAction::Copy), [combo("Ctrl+Alt+F12")]);
    }

    #[test]
    fn a_bad_entry_leaves_the_map_unchanged_and_the_error_does_not_vary() {
        let entries = overrides(&[
            ("close_tab", "Ctrl+Alt+F12"),
            ("copy", "Ctrl+???"),
            ("launch_rockets", "Ctrl+R"),
        ]);
        for _ in 0..64 {
            // Collecting anew gives this copy its own iteration order.
            let fresh: HashMap<String, ShortcutSetting> = entries
                .iter()
                .map(|(name, combo)| (name.clone(), combo.clone()))
                .collect();
            let mut map = BindingMap::default();
            let err = map.apply_overrides(&fresh).unwrap_err();
            assert!(matches!(err, KeyBindingError::UnknownKey(_)), "{err}");
            assert_eq!(bindings(&map), bindings(&BindingMap::default()));
        }
    }

    #[test]
    fn apply_overrides_removes_with_none() {
        let mut map = BindingMap::default();
        let mut overrides = HashMap::new();
        overrides.insert("copy".to_string(), one("none"));
        map.apply_overrides(&overrides).unwrap();
        assert_eq!(map.all_combos_for(KeyAction::Copy), []);
    }

    #[test]
    fn apply_overrides_removes_with_empty() {
        let mut map = BindingMap::default();
        let mut overrides = HashMap::new();
        overrides.insert("copy".to_string(), one(""));
        map.apply_overrides(&overrides).unwrap();
        assert_eq!(map.all_combos_for(KeyAction::Copy), []);
    }

    #[test]
    fn apply_overrides_rejects_bad_action() {
        let mut map = BindingMap::default();
        let mut overrides = HashMap::new();
        overrides.insert("launch_rockets".to_string(), one("Ctrl+R"));
        let err = map.apply_overrides(&overrides).unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownAction(_)));
    }

    #[test]
    fn apply_overrides_rejects_bad_combo() {
        let mut map = BindingMap::default();
        let mut overrides = HashMap::new();
        overrides.insert("copy".to_string(), one("Ctrl+???"));
        let err = map.apply_overrides(&overrides).unwrap_err();
        assert!(matches!(err, KeyBindingError::UnknownKey(_)));
    }

    #[test]
    fn empty_map_is_empty() {
        let map = BindingMap::empty();
        assert!(map.is_empty());
        assert_eq!(map.len(), 0);
    }

    #[test]
    fn iter_yields_all_bindings() {
        let map = BindingMap::default();
        let count = map.iter().count();
        assert_eq!(count, map.len());
    }

    #[test]
    fn default_switch_to_tab_bindings() {
        let map = BindingMap::default();
        let expected = [
            (BindingKey::Num1, KeyAction::SwitchToTab1),
            (BindingKey::Num2, KeyAction::SwitchToTab2),
            (BindingKey::Num3, KeyAction::SwitchToTab3),
            (BindingKey::Num4, KeyAction::SwitchToTab4),
            (BindingKey::Num5, KeyAction::SwitchToTab5),
            (BindingKey::Num6, KeyAction::SwitchToTab6),
            (BindingKey::Num7, KeyAction::SwitchToTab7),
            (BindingKey::Num8, KeyAction::SwitchToTab8),
            (BindingKey::Num9, KeyAction::SwitchToTab9),
        ];
        for (key, action) in expected {
            let combo = KeyCombo::new(key, BindingModifiers::CTRL_SHIFT);
            assert_eq!(
                map.lookup(&combo),
                Some(action),
                "default binding for {combo} should be {action}"
            );
        }
    }

    #[test]
    fn default_scroll_bindings() {
        let map = BindingMap::default();
        let expected = [
            (BindingKey::PageUp, KeyAction::ScrollPageUp),
            (BindingKey::PageDown, KeyAction::ScrollPageDown),
            (BindingKey::Home, KeyAction::ScrollToTop),
            (BindingKey::End, KeyAction::ScrollToBottom),
            (BindingKey::ArrowUp, KeyAction::ScrollLineUp),
            (BindingKey::ArrowDown, KeyAction::ScrollLineDown),
        ];
        for (key, action) in expected {
            let combo = KeyCombo::new(key, BindingModifiers::SHIFT);
            assert_eq!(
                map.lookup(&combo),
                Some(action),
                "default binding for {combo} should be {action}"
            );
        }
    }

    // ── display_label tests ──────────────────────────────────────────────

    #[test]
    fn display_label_non_empty_for_all_actions() {
        for action in KeyAction::ALL {
            let label = action.display_label();
            assert!(!label.is_empty(), "{action:?} has empty display_label()");
        }
    }

    #[test]
    fn display_label_distinct_for_all_actions() {
        let mut seen = std::collections::HashSet::new();
        for action in KeyAction::ALL {
            let label = action.display_label();
            assert!(
                seen.insert(label),
                "duplicate display_label() {label:?} for {action:?}"
            );
        }
    }

    // ── name() → FromStr round-trip completeness ─────────────────────────

    #[test]
    fn key_action_name_roundtrip_all() {
        for action in KeyAction::ALL {
            let name = action.name();
            let parsed: KeyAction = name
                .parse()
                .unwrap_or_else(|_| panic!("failed to parse name {name:?} for {action:?}"));
            assert_eq!(
                *action, parsed,
                "round-trip failed for {action:?} (name={name:?})"
            );
        }
    }

    // ── Default binding exhaustive tests ──────────────────────────────────

    #[test]
    fn default_next_tab_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(
            BindingKey::Tab,
            BindingModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        assert_eq!(map.lookup(&combo), Some(KeyAction::NextTab));
    }

    #[test]
    fn default_prev_tab_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(
            BindingKey::Tab,
            BindingModifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        );
        assert_eq!(map.lookup(&combo), Some(KeyAction::PrevTab));
    }

    #[test]
    fn default_zoom_out_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(
            BindingKey::Minus,
            BindingModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        assert_eq!(map.lookup(&combo), Some(KeyAction::ZoomOut));
    }

    #[test]
    fn default_zoom_reset_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(
            BindingKey::Num0,
            BindingModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        assert_eq!(map.lookup(&combo), Some(KeyAction::ZoomReset));
    }

    #[test]
    fn default_zoom_in_specific_combos() {
        let map = BindingMap::default();
        let combos = map.all_combos_for(KeyAction::ZoomIn);
        assert_eq!(combos.len(), 2, "ZoomIn should have exactly 2 combos");

        let equals = KeyCombo::new(
            BindingKey::Equals,
            BindingModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        let plus = KeyCombo::new(
            BindingKey::Plus,
            BindingModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        assert!(
            combos.contains(&equals),
            "ZoomIn should include Ctrl+Equals"
        );
        assert!(combos.contains(&plus), "ZoomIn should include Ctrl+Plus");
    }

    #[test]
    fn default_close_pane_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(
            BindingKey::W,
            BindingModifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        );
        // Ctrl+Shift+W now maps to ClosePane (was CloseTab before muxing).
        assert_eq!(map.lookup(&combo), Some(KeyAction::ClosePane));
    }

    #[test]
    fn default_quit_all_binding() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::Q, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::QuitAll));
    }

    #[test]
    fn pane_move_actions_have_names_labels_and_default_keys() {
        let expected = [
            (
                KeyAction::MovePaneLeft,
                "move_pane_left",
                "Move Pane Left",
                BindingKey::H,
                "Ctrl+Shift+Alt+H",
            ),
            (
                KeyAction::MovePaneDown,
                "move_pane_down",
                "Move Pane Down",
                BindingKey::J,
                "Ctrl+Shift+Alt+J",
            ),
            (
                KeyAction::MovePaneUp,
                "move_pane_up",
                "Move Pane Up",
                BindingKey::K,
                "Ctrl+Shift+Alt+K",
            ),
            (
                KeyAction::MovePaneRight,
                "move_pane_right",
                "Move Pane Right",
                BindingKey::L,
                "Ctrl+Shift+Alt+L",
            ),
            (
                KeyAction::StackPaneWithNeighbor,
                "stack_pane_with_neighbor",
                "Stack Pane with Neighbor",
                BindingKey::S,
                "Ctrl+Shift+Alt+S",
            ),
        ];
        let map = BindingMap::default();
        for (action, name, label, key, written) in expected {
            assert_eq!(action.name(), name);
            assert_eq!(action.display_label(), label);
            assert_eq!(name.parse::<KeyAction>().unwrap(), action);
            let combo = KeyCombo::new(key, BindingModifiers::CTRL_SHIFT_ALT);
            assert_eq!(written.parse::<KeyCombo>().unwrap(), combo);
            assert_eq!(map.all_combos_for(action), vec![combo], "{name}");
            assert_eq!(map.lookup(&combo), Some(action), "{name}");
        }
    }

    #[test]
    fn default_binding_total_count() {
        // The default map should have a known number of bindings.
        // This catches silent additions or removals.
        let map = BindingMap::default();
        // Count: Copy(1) + Paste(1) + PasteUnsafe(1) + NewTab(1) + NextTab(1)
        //        + PrevTab(1) + SwitchToTab1-9(9) + ZoomIn(2) + ZoomOut(1)
        //        + ZoomReset(1) + OpenSettings(1) + OpenSearch(1)
        //        + PrevCommand(1) + NextCommand(1) + ScrollPageUp(1)
        //        + ScrollPageDown(1) + ScrollToTop(1) + ScrollToBottom(1)
        //        + ScrollLineUp(1) + ScrollLineDown(1)
        //        + SplitVertical(1) + SplitHorizontal(1) + ClosePane(1)
        //        + FocusPaneLeft/Down/Up/Right(4) + ResizePaneLeft/Down/Up/Right(4)
        //        + ZoomPane(1) + NewWindow(1) + QuitAll(1) + ClearScrollback(1)
        //        + ToggleRecording(1) + UnfoldAll(1)
        //        + CopyLastCommandOutput(1) + ShowCommandHistory(1)
        //        + ToggleBroadcastInput(1) + ResetTerminal(1)
        //        + OpenCommandPalette(1)
        //        + NewTabWithPreset(1) + SwitchPreset(1)
        //        + MovePaneLeft/Down/Up/Right(4) + StackPaneWithNeighbor(1)
        //        + EnterHintsMode(1) = 59
        assert_eq!(
            map.len(),
            59,
            "default binding map should have exactly 59 bindings"
        );
    }

    #[test]
    fn default_reset_terminal_binding_is_ctrl_shift_delete() {
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::Delete, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.lookup(&combo), Some(KeyAction::ResetTerminal));
        assert_eq!(map.all_combos_for(KeyAction::ResetTerminal), vec![combo]);
        // No other default uses Delete at all, so the combo has no rival.
        let delete_bound: Vec<_> = KeyAction::ALL
            .iter()
            .flat_map(|&a| map.all_combos_for(a))
            .filter(|c| c.key == BindingKey::Delete)
            .collect();
        assert_eq!(delete_bound, vec![combo]);
    }

    #[test]
    fn reset_terminal_action_name_label_and_parse_round_trip() {
        assert_eq!(KeyAction::ResetTerminal.name(), "reset_terminal");
        assert_eq!(KeyAction::ResetTerminal.display_label(), "Reset Terminal");
        assert_eq!(
            "reset_terminal".parse::<KeyAction>().unwrap(),
            KeyAction::ResetTerminal
        );
        assert_eq!(
            "Reset_Terminal".parse::<KeyAction>().unwrap(),
            KeyAction::ResetTerminal
        );
        assert!(KeyAction::ALL.contains(&KeyAction::ResetTerminal));
    }

    #[test]
    fn tab_group_actions_name_label_and_parse_round_trip() {
        let cases = [
            (
                KeyAction::AddTabToNewGroup,
                "add_tab_to_new_group",
                "Add Tab to New Group",
            ),
            (
                KeyAction::RemoveTabFromGroup,
                "remove_tab_from_group",
                "Remove Tab from Group",
            ),
            (
                KeyAction::ToggleTabGroupCollapsed,
                "toggle_tab_group_collapsed",
                "Collapse Tab's Group",
            ),
            (
                KeyAction::ToggleLigatures,
                "toggle_ligatures",
                "Toggle Ligatures",
            ),
        ];
        for (action, name, label) in cases {
            assert_eq!(action.name(), name);
            assert_eq!(action.display_label(), label);
            assert_eq!(name.parse::<KeyAction>().unwrap(), action);
            assert!(KeyAction::ALL.contains(&action));
            assert!(BindingMap::default().combo_for(action).is_none());
        }
    }

    #[test]
    fn hints_mode_round_trips_and_is_on_ctrl_shift_e() {
        let action = KeyAction::EnterHintsMode;
        assert_eq!(action.name(), "enter_hints_mode");
        assert_eq!(action.display_label(), "Hints Mode");
        assert_eq!("enter_hints_mode".parse::<KeyAction>().unwrap(), action);
        assert!(KeyAction::ALL.contains(&action));
        let map = BindingMap::default();
        let combo = KeyCombo::new(BindingKey::E, BindingModifiers::CTRL_SHIFT);
        assert_eq!(map.all_combos_for(action), [combo]);
        assert_eq!(map.lookup(&combo), Some(action));
    }

    #[test]
    fn unbound_actions_not_in_default_map() {
        // These actions have no default binding.
        let map = BindingMap::default();
        let unbound = [
            KeyAction::CloseTab,
            KeyAction::MoveTabLeft,
            KeyAction::MoveTabRight,
            KeyAction::RenameTab,
            KeyAction::AddTabToNewGroup,
            KeyAction::RemoveTabFromGroup,
            KeyAction::ToggleTabGroupCollapsed,
            KeyAction::SelectAll,
            KeyAction::SearchNext,
            KeyAction::SearchPrev,
            KeyAction::ToggleMenuBar,
            KeyAction::ToggleLigatures,
            KeyAction::FoldPreviousCommand,
            KeyAction::FoldAll,
            KeyAction::CopyCommandOutputAtCursor,
            KeyAction::ForceClose,
        ];
        for action in unbound {
            assert!(
                map.combo_for(action).is_none(),
                "{action:?} should have no default binding"
            );
        }
    }

    // ── combo_for determinism on multi-combo action ────────────────────

    #[test]
    fn combo_for_multi_combo_action_returns_smallest_combo() {
        let map = BindingMap::default();
        // ZoomIn has Ctrl+Equals and Ctrl+Plus. combo_for must always return
        // the same one (the Ord-smallest) regardless of HashMap iteration order.
        let combo = map.combo_for(KeyAction::ZoomIn).unwrap();
        let all = map.all_combos_for(KeyAction::ZoomIn);
        assert_eq!(all.len(), 2, "ZoomIn should have exactly 2 combos");
        assert_eq!(
            combo, all[0],
            "combo_for must return the Ord-smallest combo (first in sorted all_combos_for)"
        );

        // Call combo_for multiple times and verify it is stable.
        for _ in 0..100 {
            assert_eq!(
                map.combo_for(KeyAction::ZoomIn),
                Some(combo),
                "combo_for must be deterministic across calls"
            );
        }
    }

    // ── is_alphanumeric tests ────────────────────────────────────────────

    #[test]
    fn is_alphanumeric_letters() {
        let letters = [BindingKey::A, BindingKey::B, BindingKey::C, BindingKey::Z];
        for key in letters {
            assert!(key.is_alphanumeric(), "{key:?} should be alphanumeric");
        }
    }

    #[test]
    fn is_alphanumeric_digits() {
        let digits = [BindingKey::Num0, BindingKey::Num5, BindingKey::Num9];
        for key in digits {
            assert!(key.is_alphanumeric(), "{key:?} should be alphanumeric");
        }
    }

    #[test]
    fn is_alphanumeric_non_text_keys() {
        let non_alpha = [
            BindingKey::F1,
            BindingKey::ArrowUp,
            BindingKey::PageUp,
            BindingKey::Tab,
            BindingKey::Enter,
            BindingKey::Escape,
            BindingKey::Plus,
            BindingKey::Minus,
            BindingKey::Comma,
            BindingKey::Space,
        ];
        for key in non_alpha {
            assert!(!key.is_alphanumeric(), "{key:?} should not be alphanumeric");
        }
    }

    // --- KeyAction Display ---

    #[test]
    fn key_action_display_delegates_to_name() {
        // Exercises `fmt::Display for KeyAction` (lines 899-901).
        for action in KeyAction::ALL {
            let display = format!("{action}");
            assert_eq!(display, action.name(), "Display must equal name()");
        }
    }

    // --- BindingKey::name() exhaustive coverage ---

    #[test]
    fn binding_key_name_all_variants_roundtrip() {
        // Exercises every arm of `BindingKey::name()` by iterating ALL known keys
        // and parsing their name() back.  This covers every `name()` arm that
        // binding_key_parse_* tests did not already hit.
        let all_keys = [
            BindingKey::A,
            BindingKey::B,
            BindingKey::C,
            BindingKey::D,
            BindingKey::E,
            BindingKey::F,
            BindingKey::G,
            BindingKey::H,
            BindingKey::I,
            BindingKey::J,
            BindingKey::K,
            BindingKey::L,
            BindingKey::M,
            BindingKey::N,
            BindingKey::O,
            BindingKey::P,
            BindingKey::Q,
            BindingKey::R,
            BindingKey::S,
            BindingKey::T,
            BindingKey::U,
            BindingKey::V,
            BindingKey::W,
            BindingKey::X,
            BindingKey::Y,
            BindingKey::Z,
            BindingKey::Num0,
            BindingKey::Num1,
            BindingKey::Num2,
            BindingKey::Num3,
            BindingKey::Num4,
            BindingKey::Num5,
            BindingKey::Num6,
            BindingKey::Num7,
            BindingKey::Num8,
            BindingKey::Num9,
            BindingKey::F1,
            BindingKey::F2,
            BindingKey::F3,
            BindingKey::F4,
            BindingKey::F5,
            BindingKey::F6,
            BindingKey::F7,
            BindingKey::F8,
            BindingKey::F9,
            BindingKey::F10,
            BindingKey::F11,
            BindingKey::F12,
            BindingKey::ArrowUp,
            BindingKey::ArrowDown,
            BindingKey::ArrowLeft,
            BindingKey::ArrowRight,
            BindingKey::Home,
            BindingKey::End,
            BindingKey::PageUp,
            BindingKey::PageDown,
            BindingKey::Insert,
            BindingKey::Delete,
            BindingKey::Backspace,
            BindingKey::Tab,
            BindingKey::Enter,
            BindingKey::Space,
            BindingKey::Escape,
            BindingKey::Plus,
            BindingKey::Minus,
            BindingKey::Equals,
            BindingKey::Comma,
            BindingKey::Period,
            BindingKey::Semicolon,
            BindingKey::Colon,
            BindingKey::Slash,
            BindingKey::Backslash,
            BindingKey::OpenBracket,
            BindingKey::CloseBracket,
            BindingKey::Backtick,
            BindingKey::Quote,
            BindingKey::Pipe,
        ];
        for key in all_keys {
            let name = key.name();
            let parsed: BindingKey = name.parse().unwrap_or_else(|e| {
                panic!("BindingKey::name() output {name:?} should parse back: {e}")
            });
            assert_eq!(key, parsed, "name→parse roundtrip failed for {key:?}");
        }
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn display_platform_linux_format() {
        // On Linux (the test host), display_platform should produce "Ctrl+Shift+T" style.
        let combo = KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT);
        let displayed = combo.display_platform();
        assert_eq!(displayed, "Ctrl+Shift+T");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn display_platform_macos_format() {
        let combo = KeyCombo::new(BindingKey::T, BindingModifiers::CTRL_SHIFT);
        let displayed = combo.display_platform();
        assert_eq!(displayed, "\u{2318}\u{21E7}T");
    }

    #[test]
    fn display_platform_bare_key() {
        let combo = KeyCombo::bare(BindingKey::Escape);
        let displayed = combo.display_platform();
        assert_eq!(displayed, "Escape");
    }

    #[test]
    fn combo_for_returns_bound_action() {
        let map = BindingMap::default();
        // NewTab has a default binding of Ctrl+Shift+T.
        let combo = map.combo_for(KeyAction::NewTab);
        assert!(combo.is_some(), "NewTab should have a default binding");
        let combo = combo.unwrap();
        assert_eq!(combo.key, BindingKey::T);
        assert!(combo.modifiers.ctrl);
        assert!(combo.modifiers.shift);
    }

    #[test]
    fn combo_for_returns_none_for_unbound() {
        let map = BindingMap::default();
        // CloseTab has no default binding.
        let combo = map.combo_for(KeyAction::CloseTab);
        assert!(combo.is_none(), "CloseTab should have no default binding");
    }

    // -- serde names ---------------------------------------------------------

    /// What `action` serialises as in TOML.
    fn serialised(action: KeyAction) -> String {
        match toml::Value::try_from(action).unwrap() {
            toml::Value::String(name) => name,
            other => panic!("{action:?} serialises as {other}, not a string"),
        }
    }

    /// `name` read back as an action through serde.
    fn deserialised(name: &str) -> Result<KeyAction, toml::de::Error> {
        toml::Value::String(name.to_owned()).try_into()
    }

    #[test]
    fn every_action_serialises_as_its_name() {
        for &action in KeyAction::ALL {
            assert_eq!(serialised(action), action.name(), "{action:?}");
        }
    }

    #[test]
    fn every_action_name_deserialises_to_the_action() {
        for &action in KeyAction::ALL {
            assert_eq!(deserialised(action.name()).unwrap(), action, "{action:?}");
        }
    }

    #[test]
    fn the_serde_form_is_the_form_from_str_accepts() {
        for &action in KeyAction::ALL {
            assert_eq!(action.name().parse::<KeyAction>().unwrap(), action);
            assert_eq!(serialised(action).parse::<KeyAction>().unwrap(), action);
        }
    }

    #[test]
    fn the_numbered_tab_names_written_by_earlier_versions_still_load() {
        let numbered = [
            KeyAction::SwitchToTab1,
            KeyAction::SwitchToTab2,
            KeyAction::SwitchToTab3,
            KeyAction::SwitchToTab4,
            KeyAction::SwitchToTab5,
            KeyAction::SwitchToTab6,
            KeyAction::SwitchToTab7,
            KeyAction::SwitchToTab8,
            KeyAction::SwitchToTab9,
        ];
        for (index, action) in numbered.into_iter().enumerate() {
            let number = index + 1;
            assert_eq!(
                deserialised(&format!("switch_to_tab{number}")).unwrap(),
                action
            );
            assert_eq!(
                deserialised(&format!("switch_to_tab_{number}")).unwrap(),
                action
            );
            assert_eq!(serialised(action), format!("switch_to_tab_{number}"));
        }
    }

    #[test]
    fn an_unknown_action_name_does_not_deserialise() {
        assert!(deserialised("launch_rockets").is_err());
        assert!(deserialised("switch_to_tab_10").is_err());
    }
}

/// Tests of the generated JSON Schema of [`KeyAction`], which the website's
/// keybindings reference is built from. They run only with the `schema`
/// feature: `cargo test -p freminal-common --features schema`.
#[cfg(all(test, feature = "schema"))]
mod schema_tests {
    use schemars::Schema;

    use super::KeyAction;

    #[test]
    fn every_key_action_has_a_description_in_the_schema() {
        let root = schemars::schema_for!(KeyAction);
        let alternatives = root
            .get("oneOf")
            .and_then(|alts| alts.as_array())
            .expect("every variant is documented, so the schema lists each one");

        // The schema names a variant as serde writes it, which is `name()`.
        let mut described: Vec<&str> = Vec::new();
        for alternative in alternatives {
            let alternative = <&Schema>::try_from(alternative).unwrap();
            let name = alternative.get("const").and_then(|c| c.as_str()).unwrap();
            let text = alternative.get("description").and_then(|d| d.as_str());
            assert!(
                text.is_some_and(|text| !text.trim().is_empty()),
                "{name} has no description"
            );
            described.push(name);
        }

        let serialised: Vec<String> = KeyAction::ALL
            .iter()
            .map(|action| match toml::Value::try_from(action).unwrap() {
                toml::Value::String(name) => name,
                other => panic!("{action:?} serialises as {other}, not a string"),
            })
            .collect();
        let mut declared: Vec<&str> = serialised.iter().map(String::as_str).collect();
        described.sort_unstable();
        declared.sort_unstable();
        assert_eq!(described, declared);
    }
}
