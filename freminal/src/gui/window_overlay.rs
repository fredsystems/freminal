// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The window-level overlays: every dialog and in-window text editor that
//! takes the keyboard from the terminal.
//!
//! This is the one place an overlay is registered. Adding a [`WindowOverlay`]
//! variant, placed by its priority, and the match arms the compiler then asks
//! for is enough to:
//!
//! - hold terminal input back while the overlay is open
//!   ([`FreminalGui::modal_open`]);
//! - repaint the chrome when it appears or vanishes ([`OverlayPresence`]);
//! - make the overlays that yield to it stay hidden while it is open
//!   ([`FreminalGui::overlay_cover`]).
//!
//! A pane's search bar and command-history palette are not listed. They are
//! per-pane overlays the terminal widget gates itself; an overlay that yields
//! also yields to them.

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::window::PerWindowState;

/// Declare the overlays from one list, highest priority first, so that a
/// variant cannot exist without its place in `ALL`. One left out would open
/// without taking the keyboard, and its typing would go to the shell.
macro_rules! window_overlays {
    (
        $(#[$enum_doc:meta])*
        $visibility:vis enum $name:ident {
            $($(#[$variant_doc:meta])* $variant:ident,)+
        }
    ) => {
        $(#[$enum_doc])*
        $visibility enum $name {
            $($(#[$variant_doc])* $variant,)+
        }

        impl $name {
            /// Every overlay, highest priority first.
            $visibility const ALL: [Self; [$(stringify!($variant)),+].len()] =
                [$(Self::$variant),+];
        }
    };
}

window_overlays! {
    /// A dialog or in-window text editor that takes the keyboard, highest
    /// priority first.
    ///
    /// An overlay that yields does so only to the ones before it. One order
    /// for all of them is what keeps two overlays from each yielding to the
    /// other, which would hide both while they still held the keyboard.
    ///
    /// Yielding is each overlay's own choice: only the two filterable lists
    /// do, and the others are drawn whenever they are open.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum WindowOverlay {
        /// The consent prompt at the head of the window's queue (paste,
        /// broadcast, close or protocol).
        ConsentPrompt,
        /// The inline editor of a tab's name.
        TabRenameEditor,
        /// The editor of a tab group's name and colour.
        TabGroupEditor,
        /// The prompt for a new layout's name.
        SaveLayoutPrompt,
        /// The "About Freminal" dialog.
        About,
        /// The first-run welcome overlay.
        Welcome,
        /// The filterable list of presets, to open a tab with or to give the
        /// focused pane.
        PresetPicker,
        /// The filterable list of layouts.
        LayoutPicker,
    }
}

/// Whether an overlay is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum OverlayState {
    /// The overlay is open. It may still be hidden behind one it yields to.
    Open,
    /// The overlay is closed.
    #[default]
    Closed,
}

impl OverlayState {
    /// [`Self::Open`] when `open` holds: the overlays keep their own state in
    /// different shapes, and this is where each becomes a named one.
    const fn from_open(open: bool) -> Self {
        if open { Self::Open } else { Self::Closed }
    }
}

/// Where the chrome damage decision learns that an overlay appeared or
/// vanished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresenceSource {
    /// From [`OverlayPresence`].
    Sampled,
    /// From a signal of its own that says more than open or closed: the
    /// consent prompt's id (one prompt replaced by the next is a change), or
    /// the popup presence that covers the tab bar's editors.
    OwnSignal,
}

/// Whether something that takes the keyboard covered an overlay that yields
/// to it at the start of the frame.
///
/// Sample it before any dialog or editor is drawn, because those clear their
/// own state while they draw (Escape closes the Save Layout prompt and the
/// tab rename editor in the same frame). Reading the live state after they
/// ran would let the yielding overlay take that same Escape and close with
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverlayCover {
    /// Something it yields to was open when the frame began.
    Covered,
    /// Nothing it yields to was open when the frame began.
    Clear,
}

impl WindowOverlay {
    /// How the chrome damage decision learns of this overlay.
    const fn presence_source(self) -> PresenceSource {
        match self {
            Self::SaveLayoutPrompt
            | Self::About
            | Self::Welcome
            | Self::PresetPicker
            | Self::LayoutPicker => PresenceSource::Sampled,
            Self::ConsentPrompt | Self::TabRenameEditor | Self::TabGroupEditor => {
                PresenceSource::OwnSignal
            }
        }
    }

    /// The overlays of higher priority than this one.
    fn above(self) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .take_while(move |overlay| *overlay != self)
    }
}

/// Which overlays are open, for the chrome damage decision to compare between
/// samples. An overlay whose presence is reported by a signal of its own is
/// always recorded as closed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverlayPresence([OverlayState; WindowOverlay::ALL.len()]);

impl OverlayPresence {
    /// Record `state` of every sampled overlay.
    pub(super) fn sample(state: impl Fn(WindowOverlay) -> OverlayState) -> Self {
        Self(
            WindowOverlay::ALL.map(|overlay| match overlay.presence_source() {
                PresenceSource::Sampled => state(overlay),
                PresenceSource::OwnSignal => OverlayState::Closed,
            }),
        )
    }
}

impl FreminalGui {
    /// Whether `overlay` is open in `win`.
    pub(super) fn overlay_state(
        &self,
        win: &PerWindowState,
        overlay: WindowOverlay,
    ) -> OverlayState {
        OverlayState::from_open(match overlay {
            WindowOverlay::ConsentPrompt => win.consent.is_open(),
            WindowOverlay::TabRenameEditor => win.renaming_tab.is_some(),
            WindowOverlay::TabGroupEditor => win.group_editor.is_some(),
            WindowOverlay::SaveLayoutPrompt => self.pending_save_layout.is_some(),
            WindowOverlay::About => self.about_window_open,
            WindowOverlay::Welcome => self.welcome.is_open(),
            WindowOverlay::PresetPicker => win.preset_picker.is_open(),
            WindowOverlay::LayoutPicker => win.layout_picker.is_open(),
        })
    }

    /// Whether any overlay is open. While true the terminal must release
    /// keyboard focus and ignore input (`ui_overlay_open`).
    pub(super) fn modal_open(&self, win: &PerWindowState) -> bool {
        WindowOverlay::ALL
            .into_iter()
            .any(|overlay| self.overlay_state(win, overlay) == OverlayState::Open)
    }

    /// Whether an overlay of higher priority than `overlay` is open.
    pub(super) fn higher_priority_overlay_open(
        &self,
        win: &PerWindowState,
        overlay: WindowOverlay,
    ) -> bool {
        overlay
            .above()
            .any(|above| self.overlay_state(win, above) == OverlayState::Open)
    }

    /// Whether any overlay the layout picker yields to is open.
    #[cfg(test)]
    pub(super) fn modal_other_than_layout_picker_open(&self, win: &PerWindowState) -> bool {
        self.higher_priority_overlay_open(win, WindowOverlay::LayoutPicker)
    }

    /// Sample whether anything `overlay` yields to is open: an overlay of
    /// higher priority, or a pane's search bar or command-history palette.
    /// Call it before any of them draws this frame (see [`OverlayCover`]).
    pub(super) fn overlay_cover(
        &self,
        win: &PerWindowState,
        overlay: WindowOverlay,
    ) -> OverlayCover {
        if self.higher_priority_overlay_open(win, overlay) || pane_overlay_open(win) {
            OverlayCover::Covered
        } else {
            OverlayCover::Clear
        }
    }

    /// Whether `overlay`, one that yields, is to stay hidden this frame. It
    /// is while any of these holds:
    ///
    /// - a menu dropdown or the tab bar's popup is open (`menu`, `tab_popup`,
    ///   as drawn earlier this frame);
    /// - `at_frame_start` is `Covered`: something it yields to was open when
    ///   the frame began, which keeps it hidden for the frame that closes
    ///   that, so that it cannot take the same Escape;
    /// - one of those opened since (the live state is checked too).
    ///
    /// Search bars and the command-history palette are per-pane overlays that
    /// the terminal widget gates itself rather than through `ui_overlay_open`,
    /// and they count as well.
    pub(super) fn yielding_overlay_cover(
        &self,
        win: &PerWindowState,
        overlay: WindowOverlay,
        at_frame_start: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) -> OverlayCover {
        if at_frame_start == OverlayCover::Covered
            || menu == MenuDropdown::Open
            || tab_popup == TabBarPopup::Open
        {
            OverlayCover::Covered
        } else {
            self.overlay_cover(win, overlay)
        }
    }
}

/// Whether a pane of the active tab has its search bar or command-history
/// palette open. Each draws a text field that pulls focus every frame, and
/// every pane of the tab draws its own, so any one of them counts.
pub(super) fn pane_overlay_open(win: &PerWindowState) -> bool {
    win.tabs
        .active_tab()
        .pane_tree
        .iter_panes()
        .is_ok_and(|panes| {
            panes.iter().any(|pane| {
                pane.view_state.search_state.is_open || pane.view_state.command_history.is_open
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    /// An app and its only window, with no overlay open.
    fn quiet_window() -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        // A first run opens the welcome overlay.
        let _ = gui.welcome.dismiss();
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        (gui, win)
    }

    /// Open `overlay` the way the application does.
    fn open(gui: &mut FreminalGui, win: &mut PerWindowState, overlay: WindowOverlay) {
        match overlay {
            WindowOverlay::ConsentPrompt => {
                win.consent.open_close(crate::gui::consent::ClosePrompt {
                    scope: crate::gui::close_guard::CloseScope::Pane,
                    running: Vec::new(),
                });
            }
            WindowOverlay::TabRenameEditor => {
                win.renaming_tab = Some(win.tabs.active_tab().id);
            }
            WindowOverlay::TabGroupEditor => {
                gui.apply_deferred_action(KeyAction::AddTabToNewGroup, win, WindowId::for_test(1));
                assert!(win.group_editor.is_some(), "a new group opens its editor");
            }
            WindowOverlay::SaveLayoutPrompt => gui.pending_save_layout = Some(String::new()),
            WindowOverlay::About => gui.about_window_open = true,
            WindowOverlay::Welcome => gui.welcome.open(),
            WindowOverlay::PresetPicker => win.preset_picker.open(),
            WindowOverlay::LayoutPicker => win.layout_picker.open(),
        }
    }

    fn presence(gui: &FreminalGui, win: &PerWindowState) -> OverlayPresence {
        OverlayPresence::sample(|overlay| gui.overlay_state(win, overlay))
    }

    #[test]
    fn the_layout_picker_yields_to_every_other_overlay() {
        assert_eq!(
            WindowOverlay::ALL.last(),
            Some(&WindowOverlay::LayoutPicker)
        );
    }

    /// Both lists take Up, Down, Enter and Escape, so one of them has to
    /// yield: the layout picker does.
    #[test]
    fn the_layout_picker_yields_to_the_preset_list_and_not_the_reverse() {
        let (mut gui, mut win) = quiet_window();
        open(&mut gui, &mut win, WindowOverlay::PresetPicker);
        open(&mut gui, &mut win, WindowOverlay::LayoutPicker);

        assert_eq!(
            gui.overlay_cover(&win, WindowOverlay::LayoutPicker),
            OverlayCover::Covered
        );
        assert_eq!(
            gui.overlay_cover(&win, WindowOverlay::PresetPicker),
            OverlayCover::Clear
        );
    }

    #[test]
    fn each_overlay_alone_takes_the_keyboard_from_the_terminal() {
        for overlay in WindowOverlay::ALL {
            let (mut gui, mut win) = quiet_window();
            assert!(!gui.modal_open(&win));
            open(&mut gui, &mut win, overlay);
            assert!(gui.modal_open(&win), "{overlay:?}");
        }
    }

    #[test]
    fn only_the_overlays_without_a_signal_of_their_own_change_the_presence_sample() {
        for overlay in WindowOverlay::ALL {
            let (mut gui, mut win) = quiet_window();
            let before = presence(&gui, &win);
            open(&mut gui, &mut win, overlay);
            let changed = presence(&gui, &win) != before;
            let own_signal = matches!(
                overlay,
                WindowOverlay::ConsentPrompt
                    | WindowOverlay::TabRenameEditor
                    | WindowOverlay::TabGroupEditor
            );
            assert_eq!(changed, !own_signal, "{overlay:?}");
        }
    }

    #[test]
    fn an_overlay_is_covered_by_the_ones_before_it_and_by_no_other() {
        for (opened_at, opened) in WindowOverlay::ALL.into_iter().enumerate() {
            let (mut gui, mut win) = quiet_window();
            open(&mut gui, &mut win, opened);
            for (index, overlay) in WindowOverlay::ALL.into_iter().enumerate() {
                let expected = if opened_at < index {
                    OverlayCover::Covered
                } else {
                    OverlayCover::Clear
                };
                assert_eq!(
                    gui.overlay_cover(&win, overlay),
                    expected,
                    "{overlay:?} with {opened:?} open"
                );
            }
        }
    }

    #[test]
    fn with_every_overlay_open_exactly_one_is_not_covered() {
        let (mut gui, mut win) = quiet_window();
        for overlay in WindowOverlay::ALL {
            open(&mut gui, &mut win, overlay);
        }
        let clear: Vec<_> = WindowOverlay::ALL
            .into_iter()
            .filter(|overlay| gui.overlay_cover(&win, *overlay) == OverlayCover::Clear)
            .collect();
        assert_eq!(clear, [WindowOverlay::ConsentPrompt]);
    }

    #[test]
    fn a_pane_search_bar_covers_an_overlay_but_is_not_one() {
        let (gui, mut win) = quiet_window();
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane")
            .view_state
            .search_state
            .is_open = true;
        assert_eq!(
            gui.overlay_cover(&win, WindowOverlay::LayoutPicker),
            OverlayCover::Covered
        );
        assert!(!gui.modal_open(&win));
    }
}
