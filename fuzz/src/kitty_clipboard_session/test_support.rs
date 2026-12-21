// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Builders shared by the unit tests of the sibling modules.

use super::ledger::{Ledger, Quiescence};
use super::ops::{
    DataSpec, EntrySpec, MarkerUse, MimeShape, MimeSpec, ReadSpec, SecretSpec, TagShape, TagSpec,
    WriteEnd, WriteSpec,
};
use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;

/// A small deterministic byte generator (xorshift), so no test depends on
/// a random source.
pub(super) fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
        })
        .collect()
}

pub(super) fn plain() -> TagSpec {
    TagSpec {
        shape: TagShape::Plain,
        pad: 0,
    }
}

pub(super) fn marked_data(len: usize) -> DataSpec {
    DataSpec {
        marker: MarkerUse::Marked,
        fuzz: vec![b'x'; len],
        repeat: 1,
    }
}

pub(super) fn plain_text() -> MimeSpec {
    MimeSpec {
        shape: MimeShape::TextPlain,
        tail: 0,
    }
}

pub(super) fn write_spec(end: WriteEnd) -> WriteSpec {
    WriteSpec {
        tag: plain(),
        location: ClipboardLocation::Clipboard,
        entries: vec![EntrySpec {
            mime: plain_text(),
            data: marked_data(3),
        }],
        aliases: Vec::new(),
        split_seed: 0,
        end,
    }
}

pub(super) fn read_spec(types: Vec<MimeSpec>) -> ReadSpec {
    ReadSpec {
        tag: plain(),
        location: ClipboardLocation::Clipboard,
        types,
        pw: SecretSpec::Absent,
        name: SecretSpec::Absent,
    }
}

/// A ledger that has settled, ready for hand-made violations.
pub(super) fn settled() -> Ledger {
    let mut ledger = Ledger::new();
    ledger.finish(Quiescence::Reached, 0);
    ledger
}

pub(super) fn done(kind: &str, id: &str) -> Vec<u8> {
    format!("\x1b]5522;type={kind}:status=DONE:id={id}\x1b\\").into_bytes()
}
