// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECSCUSR with a parameter above 6 selects nothing (xterm's `CASE_DECSCUSR`
//! has no arm for it), so the cursor style stays as it was.

mod vttest_common;
use freminal_common::cursor::CursorVisualStyle;
use vttest_common::VtTestHelper;

fn style_after(setup: &[u8], request: &[u8]) -> CursorVisualStyle {
    let mut h = VtTestHelper::new_default();
    h.feed(setup);
    h.feed(request);
    h.state.handler.cursor_visual_style()
}

#[test]
fn a_parameter_above_six_leaves_the_style_unchanged() {
    for request in [&b"\x1b[7 q"[..], b"\x1b[255 q", b"\x1b[99999999999 q"] {
        assert_eq!(
            style_after(b"\x1b[6 q", request),
            CursorVisualStyle::VerticalLineCursorSteady,
            "{request:?}"
        );
    }
}

#[test]
fn parameters_one_to_six_still_select_their_styles() {
    for (request, style) in [
        (&b"\x1b[1 q"[..], CursorVisualStyle::BlockCursorBlink),
        (b"\x1b[2 q", CursorVisualStyle::BlockCursorSteady),
        (b"\x1b[3 q", CursorVisualStyle::UnderlineCursorBlink),
        (b"\x1b[4 q", CursorVisualStyle::UnderlineCursorSteady),
        (b"\x1b[5 q", CursorVisualStyle::VerticalLineCursorBlink),
        (b"\x1b[6 q", CursorVisualStyle::VerticalLineCursorSteady),
    ] {
        assert_eq!(style_after(b"", request), style, "{request:?}");
    }
}
