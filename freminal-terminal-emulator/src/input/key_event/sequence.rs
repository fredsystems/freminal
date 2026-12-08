// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the native key encoders share: the family the active flags select, the
//! modifier and event parameters of a `CSI` sequence, and how a sequence is
//! numbered.
//!
//! The flags and the two families are those of the kitty keyboard protocol:
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>.

use std::io::Write as _;

use crate::input::{KeyModifiers, TerminalInputPayload};

/// The flag that disambiguates escape codes.
const FLAG_DISAMBIGUATE: u32 = 1;
/// The flag that reports event types.
pub(super) const FLAG_REPORT_EVENTS: u32 = 2;
/// The flag that reports every key as an escape code.
pub(super) const FLAG_REPORT_ALL: u32 = 8;

/// Room for the longest sequence: an introducer, a five-digit code point, a
/// three-digit modifier parameter, an event field and a final byte.
pub(super) const SEQUENCE_CAPACITY: usize = 16;

/// Which family of encodings the active flags select.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Family {
    /// The legacy encoding.
    Legacy,
    /// The kitty keyboard protocol's non-legacy forms.
    Kitty,
}

impl Family {
    pub(super) const fn of(flags: u32) -> Self {
        if flags & (FLAG_DISAMBIGUATE | FLAG_REPORT_EVENTS | FLAG_REPORT_ALL) != 0 {
            Self::Kitty
        } else {
            Self::Legacy
        }
    }
}

/// The modifier and event parameters of a sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Params {
    /// The modifier parameter, `1 +` the modifier bits, when a modifier is held.
    pub(super) modifier: Option<u16>,
    /// The event field, for a repeat or release under flag 2.
    pub(super) event: Option<u8>,
}

impl Params {
    pub(super) const fn is_empty(self) -> bool {
        self.modifier.is_none() && self.event.is_none()
    }

    /// Write `;<modifier>[:<event>]`. A bare event field follows a modifier
    /// field of `1`, as the spec requires.
    pub(super) fn write(self, bytes: &mut Vec<u8>) {
        // Writing to a `Vec<u8>` cannot fail.
        let _ = write!(bytes, ";{}", self.modifier.unwrap_or(1));
        if let Some(event) = self.event {
            let _ = write!(bytes, ":{event}");
        }
    }
}

/// Write `<number>[;<modifier>[:<event>]]<last>`.
pub(super) fn write_numbered(bytes: &mut Vec<u8>, number: u32, params: Params, last: u8) {
    // Writing to a `Vec<u8>` cannot fail.
    let _ = write!(bytes, "{number}");
    if !params.is_empty() {
        params.write(bytes);
    }
    bytes.push(last);
}

/// The legacy modifier parameter: the held modifiers without the lock bits.
pub(super) const fn legacy_modifier(mods: KeyModifiers) -> Option<u16> {
    KeyModifiers {
        caps_lock: false,
        num_lock: false,
        ..mods
    }
    .modifier_param()
}

/// No bytes at all: an event the active flags do not report.
pub(super) const fn nothing() -> TerminalInputPayload {
    TerminalInputPayload::Many(b"")
}
