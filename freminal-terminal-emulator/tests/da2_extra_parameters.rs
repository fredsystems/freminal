// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DA2 with parameters after the first, end to end.
//!
//! xterm's `CASE_DA2` looks at the first parameter only: omitted or 0 is
//! answered, whatever follows it, and any other value is not.

mod vttest_common;
use vttest_common::VtTestHelper;

fn reply_to(request: &[u8]) -> Vec<u8> {
    let mut h = VtTestHelper::new_default();
    let _ = h.drain_pty_writes();
    h.feed(request);
    h.drain_pty_writes_concatenated()
}

#[test]
fn extra_parameters_after_a_zero_or_omitted_first_are_ignored() {
    for request in [&b"\x1b[>0;1c"[..], b"\x1b[>;5c", b"\x1b[>0;1;2c"] {
        assert_eq!(reply_to(request), b"\x1b[>65;0;0c", "{request:?}");
    }
}

#[test]
fn a_non_zero_first_parameter_is_not_answered() {
    for request in [&b"\x1b[>1;0c"[..], b"\x1b[>1c", b"\x1b[>1;5c"] {
        assert_eq!(reply_to(request), b"", "{request:?}");
    }
}
