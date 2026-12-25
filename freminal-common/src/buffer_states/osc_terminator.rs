// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The terminator that ended an OSC sequence.
//!
//! xterm answers an OSC query with the terminator the query used (xterm's
//! `ctlseqs.txt`: it "accepts either BEL or ST for terminating OSC sequences,
//! and when returning information, uses the same terminator used in a
//! query"), because an application that sent `BEL` often reads the
//! reply up to `BEL` and would wait forever for an `ST`.

/// How an OSC sequence ended.
///
/// `St` covers every string-terminator form: `ESC \`, the 8-bit C1 `0x9C`,
/// and a sequence cut short by a bare ESC. The bytes a reply uses for `St` are
/// chosen by the reply writer (7-bit or 8-bit, per S8C1T), not by how the
/// query's `ST` was spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OscTerminator {
    /// `BEL` (`0x07`).
    Bel,
    /// The string terminator.
    #[default]
    St,
}

#[cfg(test)]
mod tests {
    use super::OscTerminator;

    #[test]
    fn default_is_the_string_terminator() {
        assert_eq!(OscTerminator::default(), OscTerminator::St);
    }
}
