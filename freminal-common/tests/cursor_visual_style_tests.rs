// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::cursor::CursorVisualStyle; // adjust module path if needed
use proptest::{prop_assert_eq, proptest};

// ---------- Deterministic Unit Tests ----------

#[test]
fn default_is_block_cursor_steady() {
    assert_eq!(
        CursorVisualStyle::default(),
        CursorVisualStyle::BlockCursorSteady
    );
}

#[test]
fn equality_and_debug_work() {
    let a = CursorVisualStyle::BlockCursorBlink;
    let b = CursorVisualStyle::BlockCursorBlink;
    let c = CursorVisualStyle::UnderlineCursorSteady;

    assert_eq!(a, b);
    assert_ne!(a, c);

    // Debug output should contain the variant name
    let dbg = format!("{a:?}");
    assert!(dbg.contains("BlockCursorBlink"));
}

#[test]
fn from_decscusr_maps_one_to_six() {
    for (ps, style) in [
        (1, CursorVisualStyle::BlockCursorBlink),
        (2, CursorVisualStyle::BlockCursorSteady),
        (3, CursorVisualStyle::UnderlineCursorBlink),
        (4, CursorVisualStyle::UnderlineCursorSteady),
        (5, CursorVisualStyle::VerticalLineCursorBlink),
        (6, CursorVisualStyle::VerticalLineCursorSteady),
    ] {
        assert_eq!(CursorVisualStyle::from_decscusr(ps), Some(style), "{ps}");
    }
}

#[test]
fn from_decscusr_selects_nothing_for_zero_and_above_six() {
    for v in [0, 7, 42, 255, usize::MAX] {
        assert_eq!(CursorVisualStyle::from_decscusr(v), None, "{v}");
    }
}

proptest! {
    /// Only 1..=6 select a style.
    #[test]
    fn from_decscusr_is_some_exactly_for_one_to_six(value in proptest::num::usize::ANY) {
        prop_assert_eq!(
            CursorVisualStyle::from_decscusr(value).is_some(),
            (1..=6).contains(&value)
        );
    }
}
