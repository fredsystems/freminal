// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Helpers shared by the buffer's test modules.

use freminal_common::buffer_states::tchar::TChar;

/// `s` as ASCII cells. A character outside ASCII becomes `?`, so a fixture
/// that strays from ASCII shows up as wrong text rather than wrapped bytes.
pub(super) fn ascii_text(s: &str) -> Vec<TChar> {
    s.chars()
        .map(|c| TChar::Ascii(u8::try_from(c).unwrap_or(b'?')))
        .collect()
}
