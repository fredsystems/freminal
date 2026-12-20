// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pure resolution of how a pane's cursor should be drawn.
//!
//! The cursor's appearance depends on four independent facts: whether the
//! terminal application wants it shown (`DECTCEM`), whether the pane is in
//! echo-off (password prompt) mode, whether the pane and window currently have
//! focus, and the user's [`UnfocusedCursorStyle`] preference. This module
//! folds those into a single [`CursorAppearance`] so the renderer can decide
//! with one `match` instead of scattered focus checks.
//!
//! The module is deliberately pure: it depends on no egui, renderer, or
//! snapshot type beyond [`CursorVisualStyle`]. Blink gating for
//! [`CursorAppearance::Solid`] stays in the renderer's
//! `cursor_blink_is_visible`; this module only decides *what* to draw, not
//! *when* it is in the visible half of a blink cycle.

use freminal_common::buffer_states::multi_cursor::ExtraCursorShape;
use freminal_common::config::UnfocusedCursorStyle;
use freminal_common::cursor::CursorVisualStyle;

use super::input::PaneFocus;
use crate::gui::frame_drain::WindowFocus;

/// The combined focus state that determines whether a cursor is drawn as
/// focused or unfocused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorFocus {
    /// The window is focused and this is the active pane.
    Focused,
    /// The window is focused but this pane is not the active one.
    InactivePane,
    /// The window does not have input focus (regardless of which pane is
    /// active within it).
    UnfocusedWindow,
}

/// How the cursor should be drawn for one pane in one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorAppearance {
    /// No cursor is drawn.
    Hidden,
    /// The pane is waiting for a password (echo is off) and the cursor would
    /// have been shown: the renderer draws no cursor geometry, and the pane
    /// paints a lock glyph where the cursor would be. It occupies the cursor's
    /// place on screen, so it moves with the cursor, is hidden when the cursor
    /// is, and its pixels are the cursor's damage.
    Locked,
    /// A solid cursor in the given DECSCUSR style. Whether a blinking style
    /// is currently in the visible half of its cycle is decided by the
    /// renderer, not here.
    Solid(CursorVisualStyle),
    /// A steady hollow block.
    Hollow,
}

/// Whether the terminal application has asked for the cursor to be shown
/// (derived from `snap.show_cursor`, i.e. `DECTCEM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorVisibility {
    /// The application wants the cursor shown.
    Shown,
    /// The application has hidden the cursor.
    Hidden,
}

impl CursorVisibility {
    /// Build from the snapshot's raw `show_cursor` flag (`DECTCEM`).
    #[must_use]
    pub const fn from_bool(show_cursor: bool) -> Self {
        if show_cursor {
            Self::Shown
        } else {
            Self::Hidden
        }
    }
}

/// Whether the pane's terminal is in echo-off mode (e.g. a password prompt),
/// in which the cursor is replaced by a lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoState {
    /// Normal echo; the cursor is not suppressed on this account.
    Normal,
    /// Echo is off; the cursor is shown as a lock.
    EchoOff,
}

impl EchoState {
    /// Build from the pane's raw echo-off flag.
    #[must_use]
    pub const fn from_echo_off(echo_off: bool) -> Self {
        if echo_off {
            Self::EchoOff
        } else {
            Self::Normal
        }
    }
}

/// Everything [`resolve_cursor_appearance`] needs to decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorAppearanceInputs {
    /// Whether the application wants the cursor shown.
    pub snapshot_visible: CursorVisibility,
    /// Whether the pane is in echo-off mode.
    pub echo: EchoState,
    /// The combined pane/window focus state.
    pub focus: CursorFocus,
    /// The application's DECSCUSR style.
    pub style: CursorVisualStyle,
    /// The user's preference for unfocused cursors.
    pub unfocused_style: UnfocusedCursorStyle,
}

/// Combine pane focus and window focus into a [`CursorFocus`].
///
/// An unfocused window wins over an inactive pane: when the window itself
/// lacks focus, the pane's own active/inactive status is irrelevant.
pub(crate) const fn cursor_focus(pane: PaneFocus, window: WindowFocus) -> CursorFocus {
    match (window, pane) {
        (WindowFocus::Unfocused, _) => CursorFocus::UnfocusedWindow,
        (WindowFocus::Focused, PaneFocus::Inactive) => CursorFocus::InactivePane,
        (WindowFocus::Focused, PaneFocus::Active) => CursorFocus::Focused,
    }
}

/// The steady counterpart of a DECSCUSR style. Steady styles map to
/// themselves.
const fn steady_variant(style: &CursorVisualStyle) -> CursorVisualStyle {
    match style {
        CursorVisualStyle::BlockCursorBlink | CursorVisualStyle::BlockCursorSteady => {
            CursorVisualStyle::BlockCursorSteady
        }
        CursorVisualStyle::UnderlineCursorBlink | CursorVisualStyle::UnderlineCursorSteady => {
            CursorVisualStyle::UnderlineCursorSteady
        }
        CursorVisualStyle::VerticalLineCursorBlink
        | CursorVisualStyle::VerticalLineCursorSteady => {
            CursorVisualStyle::VerticalLineCursorSteady
        }
    }
}

/// Decide how the cursor is drawn.
///
/// - A cursor the application hid (and the snapshot hides it while the view is
///   scrolled back), or one the unfocused style hides, is
///   [`CursorAppearance::Hidden`] in every focus state.
/// - When focused, the application's style is kept exactly (blink included).
/// - When not focused, the user's [`UnfocusedCursorStyle`] applies: `Hollow`
///   draws a hollow block, `Unchanged` keeps the shape but forces it steady,
///   and `Hidden` draws nothing.
/// - Echo-off mode turns whatever would have been drawn into
///   [`CursorAppearance::Locked`], so the lock is shown exactly when the cursor
///   would have been, and never otherwise.
#[must_use]
pub fn resolve_cursor_appearance(inputs: &CursorAppearanceInputs) -> CursorAppearance {
    if inputs.snapshot_visible == CursorVisibility::Hidden {
        return CursorAppearance::Hidden;
    }

    let drawn = match inputs.focus {
        CursorFocus::Focused => CursorAppearance::Solid(inputs.style.clone()),
        CursorFocus::InactivePane | CursorFocus::UnfocusedWindow => match inputs.unfocused_style {
            UnfocusedCursorStyle::Hollow => CursorAppearance::Hollow,
            UnfocusedCursorStyle::Unchanged => {
                CursorAppearance::Solid(steady_variant(&inputs.style))
            }
            UnfocusedCursorStyle::Hidden => CursorAppearance::Hidden,
        },
    };
    match (inputs.echo, &drawn) {
        (EchoState::EchoOff, CursorAppearance::Hidden) | (EchoState::Normal, _) => drawn,
        (EchoState::EchoOff, _) => CursorAppearance::Locked,
    }
}

/// Whether a DECSCUSR style blinks.
const fn style_blinks(style: &CursorVisualStyle) -> BlinkState {
    match style {
        CursorVisualStyle::BlockCursorBlink
        | CursorVisualStyle::UnderlineCursorBlink
        | CursorVisualStyle::VerticalLineCursorBlink => BlinkState::Blinking,
        CursorVisualStyle::BlockCursorSteady
        | CursorVisualStyle::UnderlineCursorSteady
        | CursorVisualStyle::VerticalLineCursorSteady => BlinkState::Steady,
    }
}

/// Whether a DECSCUSR style is in its blinking or its steady form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlinkState {
    /// The style blinks.
    Blinking,
    /// The style is steady.
    Steady,
}

/// The DECSCUSR style an extra cursor of `shape` is drawn with while the main
/// cursor has style `main`: the shape's own glyph with the main cursor's blink
/// state, or the main style itself for [`ExtraCursorShape::FollowMain`].
fn extra_cursor_style(shape: ExtraCursorShape, main: &CursorVisualStyle) -> CursorVisualStyle {
    let blink = style_blinks(main);
    match (shape, blink) {
        (ExtraCursorShape::FollowMain, _) => main.clone(),
        (ExtraCursorShape::Block, BlinkState::Blinking) => CursorVisualStyle::BlockCursorBlink,
        (ExtraCursorShape::Block, BlinkState::Steady) => CursorVisualStyle::BlockCursorSteady,
        (ExtraCursorShape::Beam, BlinkState::Blinking) => {
            CursorVisualStyle::VerticalLineCursorBlink
        }
        (ExtraCursorShape::Beam, BlinkState::Steady) => CursorVisualStyle::VerticalLineCursorSteady,
        (ExtraCursorShape::Underline, BlinkState::Blinking) => {
            CursorVisualStyle::UnderlineCursorBlink
        }
        (ExtraCursorShape::Underline, BlinkState::Steady) => {
            CursorVisualStyle::UnderlineCursorSteady
        }
    }
}

/// How each shape of extra cursor is drawn this frame.
///
/// The extras share the main cursor's blink state and focus treatment, but the
/// protocol says the main cursor's visibility does not affect them: DECTCEM
/// and echo-off hide only the main cursor. So the inputs are the main cursor's
/// own except that the visibility pair is dropped. Every shape is resolved once
/// per frame and looked up per run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraCursorAppearances {
    /// The appearance of a block extra.
    block: CursorAppearance,
    /// The appearance of a beam extra.
    beam: CursorAppearance,
    /// The appearance of an underline extra.
    underline: CursorAppearance,
    /// The appearance of a follow-main extra: the main cursor's own style,
    /// resolved every frame so a later DECSCUSR changes it.
    follow: CursorAppearance,
}

impl ExtraCursorAppearances {
    /// Resolve every shape from the main cursor's inputs.
    ///
    /// `main.snapshot_visible` and `main.echo` are ignored: they describe the
    /// main cursor's visibility only.
    #[must_use]
    pub fn resolve(main: &CursorAppearanceInputs) -> Self {
        let resolve_shape = |shape| {
            resolve_cursor_appearance(&CursorAppearanceInputs {
                snapshot_visible: CursorVisibility::Shown,
                echo: EchoState::Normal,
                focus: main.focus,
                style: extra_cursor_style(shape, &main.style),
                unfocused_style: main.unfocused_style,
            })
        };
        Self {
            block: resolve_shape(ExtraCursorShape::Block),
            beam: resolve_shape(ExtraCursorShape::Beam),
            underline: resolve_shape(ExtraCursorShape::Underline),
            follow: resolve_shape(ExtraCursorShape::FollowMain),
        }
    }

    /// The appearance of an extra cursor of `shape`.
    #[must_use]
    pub const fn of(&self, shape: ExtraCursorShape) -> &CursorAppearance {
        match shape {
            ExtraCursorShape::Block => &self.block,
            ExtraCursorShape::Beam => &self.beam,
            ExtraCursorShape::Underline => &self.underline,
            ExtraCursorShape::FollowMain => &self.follow,
        }
    }

    /// The follow-main appearance. It is a function of the main style, the
    /// focus and the unfocused preference, and the other three shapes are
    /// functions of the same inputs plus only the shape, so a change to any
    /// input changes this value: it is what change detection compares.
    #[must_use]
    pub const fn follow_main(&self) -> &CursorAppearance {
        &self.follow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STYLES: [CursorVisualStyle; 6] = [
        CursorVisualStyle::BlockCursorBlink,
        CursorVisualStyle::BlockCursorSteady,
        CursorVisualStyle::UnderlineCursorBlink,
        CursorVisualStyle::UnderlineCursorSteady,
        CursorVisualStyle::VerticalLineCursorBlink,
        CursorVisualStyle::VerticalLineCursorSteady,
    ];

    const ALL_VISIBILITY: [CursorVisibility; 2] =
        [CursorVisibility::Shown, CursorVisibility::Hidden];

    const ALL_ECHO: [EchoState; 2] = [EchoState::Normal, EchoState::EchoOff];

    const ALL_FOCUS: [CursorFocus; 3] = [
        CursorFocus::Focused,
        CursorFocus::InactivePane,
        CursorFocus::UnfocusedWindow,
    ];

    const ALL_UNFOCUSED: [UnfocusedCursorStyle; 3] = [
        UnfocusedCursorStyle::Hollow,
        UnfocusedCursorStyle::Unchanged,
        UnfocusedCursorStyle::Hidden,
    ];

    /// The expected steady style for each entry of `ALL_STYLES`, written out
    /// independently of `steady_variant`.
    const EXPECTED_STEADY: [CursorVisualStyle; 6] = [
        CursorVisualStyle::BlockCursorSteady,
        CursorVisualStyle::BlockCursorSteady,
        CursorVisualStyle::UnderlineCursorSteady,
        CursorVisualStyle::UnderlineCursorSteady,
        CursorVisualStyle::VerticalLineCursorSteady,
        CursorVisualStyle::VerticalLineCursorSteady,
    ];

    #[test]
    fn resolve_exhaustive_table() {
        let mut cases = 0_usize;
        for visibility in ALL_VISIBILITY {
            for echo in ALL_ECHO {
                for focus in ALL_FOCUS {
                    for (style, steady) in ALL_STYLES.iter().zip(EXPECTED_STEADY.iter()) {
                        for unfocused_style in ALL_UNFOCUSED {
                            let inputs = CursorAppearanceInputs {
                                snapshot_visible: visibility,
                                echo,
                                focus,
                                style: style.clone(),
                                unfocused_style,
                            };
                            let got = resolve_cursor_appearance(&inputs);
                            cases += 1;

                            let shown_when_echoing = if visibility == CursorVisibility::Hidden {
                                CursorAppearance::Hidden
                            } else if focus == CursorFocus::Focused {
                                CursorAppearance::Solid(style.clone())
                            } else {
                                match unfocused_style {
                                    UnfocusedCursorStyle::Hollow => CursorAppearance::Hollow,
                                    UnfocusedCursorStyle::Unchanged => {
                                        CursorAppearance::Solid(steady.clone())
                                    }
                                    UnfocusedCursorStyle::Hidden => CursorAppearance::Hidden,
                                }
                            };
                            let expected = match (echo, &shown_when_echoing) {
                                (EchoState::EchoOff, CursorAppearance::Hidden)
                                | (EchoState::Normal, _) => shown_when_echoing,
                                (EchoState::EchoOff, _) => CursorAppearance::Locked,
                            };
                            assert_eq!(got, expected, "inputs: {inputs:?}");
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 2 * 2 * 3 * 6 * 3);
    }

    #[test]
    fn focused_preserves_blink_variant() {
        let inputs = CursorAppearanceInputs {
            snapshot_visible: CursorVisibility::Shown,
            echo: EchoState::Normal,
            focus: CursorFocus::Focused,
            style: CursorVisualStyle::BlockCursorBlink,
            unfocused_style: UnfocusedCursorStyle::Unchanged,
        };
        assert_eq!(
            resolve_cursor_appearance(&inputs),
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink)
        );
    }

    #[test]
    fn unfocused_unchanged_makes_blink_steady() {
        let inputs = CursorAppearanceInputs {
            snapshot_visible: CursorVisibility::Shown,
            echo: EchoState::Normal,
            focus: CursorFocus::InactivePane,
            style: CursorVisualStyle::VerticalLineCursorBlink,
            unfocused_style: UnfocusedCursorStyle::Unchanged,
        };
        assert_eq!(
            resolve_cursor_appearance(&inputs),
            CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady)
        );
    }

    #[test]
    fn visibility_and_echo_constructors_map_the_raw_flags() {
        assert_eq!(CursorVisibility::from_bool(true), CursorVisibility::Shown);
        assert_eq!(CursorVisibility::from_bool(false), CursorVisibility::Hidden);
        assert_eq!(EchoState::from_echo_off(true), EchoState::EchoOff);
        assert_eq!(EchoState::from_echo_off(false), EchoState::Normal);
    }

    #[test]
    fn cursor_focus_active_pane_focused_window() {
        assert_eq!(
            cursor_focus(PaneFocus::Active, WindowFocus::Focused),
            CursorFocus::Focused
        );
    }

    #[test]
    fn cursor_focus_inactive_pane_focused_window() {
        assert_eq!(
            cursor_focus(PaneFocus::Inactive, WindowFocus::Focused),
            CursorFocus::InactivePane
        );
    }

    #[test]
    fn cursor_focus_active_pane_unfocused_window() {
        assert_eq!(
            cursor_focus(PaneFocus::Active, WindowFocus::Unfocused),
            CursorFocus::UnfocusedWindow
        );
    }

    #[test]
    fn cursor_focus_inactive_pane_unfocused_window() {
        assert_eq!(
            cursor_focus(PaneFocus::Inactive, WindowFocus::Unfocused),
            CursorFocus::UnfocusedWindow
        );
    }

    fn main_inputs(
        visibility: CursorVisibility,
        echo: EchoState,
        focus: CursorFocus,
        style: CursorVisualStyle,
        unfocused_style: UnfocusedCursorStyle,
    ) -> CursorAppearanceInputs {
        CursorAppearanceInputs {
            snapshot_visible: visibility,
            echo,
            focus,
            style,
            unfocused_style,
        }
    }

    const ALL_SHAPES: [ExtraCursorShape; 4] = [
        ExtraCursorShape::Block,
        ExtraCursorShape::Beam,
        ExtraCursorShape::Underline,
        ExtraCursorShape::FollowMain,
    ];

    #[test]
    fn extras_ignore_the_main_cursors_visibility() {
        // DECTCEM hidden and echo-off both hide only the main cursor.
        for visibility in ALL_VISIBILITY {
            for echo in ALL_ECHO {
                let inputs = main_inputs(
                    visibility,
                    echo,
                    CursorFocus::Focused,
                    CursorVisualStyle::BlockCursorBlink,
                    UnfocusedCursorStyle::Hollow,
                );
                let appearances = ExtraCursorAppearances::resolve(&inputs);
                for shape in ALL_SHAPES {
                    assert!(
                        matches!(appearances.of(shape), CursorAppearance::Solid(_)),
                        "{shape:?} with {visibility:?} / {echo:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn focused_extras_take_their_shape_with_the_main_blink_state() {
        let blinking = ExtraCursorAppearances::resolve(&main_inputs(
            CursorVisibility::Shown,
            EchoState::Normal,
            CursorFocus::Focused,
            CursorVisualStyle::UnderlineCursorBlink,
            UnfocusedCursorStyle::Hollow,
        ));
        assert_eq!(
            blinking.of(ExtraCursorShape::Block),
            &CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink)
        );
        assert_eq!(
            blinking.of(ExtraCursorShape::Beam),
            &CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorBlink)
        );
        assert_eq!(
            blinking.of(ExtraCursorShape::Underline),
            &CursorAppearance::Solid(CursorVisualStyle::UnderlineCursorBlink)
        );

        let steady = ExtraCursorAppearances::resolve(&main_inputs(
            CursorVisibility::Shown,
            EchoState::Normal,
            CursorFocus::Focused,
            CursorVisualStyle::BlockCursorSteady,
            UnfocusedCursorStyle::Hollow,
        ));
        assert_eq!(
            steady.of(ExtraCursorShape::Beam),
            &CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady)
        );
        assert_eq!(
            steady.of(ExtraCursorShape::Underline),
            &CursorAppearance::Solid(CursorVisualStyle::UnderlineCursorSteady)
        );
    }

    #[test]
    fn follow_main_extras_track_the_main_style_exactly() {
        for style in ALL_STYLES {
            let appearances = ExtraCursorAppearances::resolve(&main_inputs(
                CursorVisibility::Shown,
                EchoState::Normal,
                CursorFocus::Focused,
                style.clone(),
                UnfocusedCursorStyle::Hollow,
            ));
            assert_eq!(
                appearances.of(ExtraCursorShape::FollowMain),
                &CursorAppearance::Solid(style)
            );
            assert_eq!(
                appearances.follow_main(),
                appearances.of(ExtraCursorShape::FollowMain)
            );
        }
    }

    #[test]
    fn unfocused_extras_follow_the_unfocused_preference() {
        for focus in [CursorFocus::InactivePane, CursorFocus::UnfocusedWindow] {
            let hollow = ExtraCursorAppearances::resolve(&main_inputs(
                CursorVisibility::Shown,
                EchoState::Normal,
                focus,
                CursorVisualStyle::BlockCursorBlink,
                UnfocusedCursorStyle::Hollow,
            ));
            let hidden = ExtraCursorAppearances::resolve(&main_inputs(
                CursorVisibility::Shown,
                EchoState::Normal,
                focus,
                CursorVisualStyle::BlockCursorBlink,
                UnfocusedCursorStyle::Hidden,
            ));
            let unchanged = ExtraCursorAppearances::resolve(&main_inputs(
                CursorVisibility::Shown,
                EchoState::Normal,
                focus,
                CursorVisualStyle::BlockCursorBlink,
                UnfocusedCursorStyle::Unchanged,
            ));
            for shape in ALL_SHAPES {
                assert_eq!(hollow.of(shape), &CursorAppearance::Hollow, "{shape:?}");
                assert_eq!(hidden.of(shape), &CursorAppearance::Hidden, "{shape:?}");
            }
            // The steady counterpart of each shape.
            assert_eq!(
                unchanged.of(ExtraCursorShape::Beam),
                &CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady)
            );
            assert_eq!(
                unchanged.of(ExtraCursorShape::FollowMain),
                &CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady)
            );
        }
    }

    #[test]
    fn a_main_style_change_changes_the_follow_main_appearance() {
        // Change detection compares this value, so it must move with the style
        // even while the main cursor itself is hidden by DECTCEM.
        let resolve = |style| {
            ExtraCursorAppearances::resolve(&main_inputs(
                CursorVisibility::Hidden,
                EchoState::Normal,
                CursorFocus::Focused,
                style,
                UnfocusedCursorStyle::Hollow,
            ))
        };
        assert_ne!(
            resolve(CursorVisualStyle::BlockCursorSteady).follow_main(),
            resolve(CursorVisualStyle::VerticalLineCursorSteady).follow_main()
        );
        assert_ne!(
            resolve(CursorVisualStyle::BlockCursorSteady).follow_main(),
            resolve(CursorVisualStyle::BlockCursorBlink).follow_main()
        );
    }
}
