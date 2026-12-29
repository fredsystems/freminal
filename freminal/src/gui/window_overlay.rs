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
//! also yields to them. In turn the palette leaves the keyboard alone while an
//! overlay that does not yield to it is open, or a tab is being dragged
//! ([`FreminalGui::focused_palette_input`]).

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarDragState, TabBarPopup};
use super::select_list::ListInput;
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

/// What the tab bar says of a tab drag, for
/// [`FreminalGui::focused_palette_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TabDrag {
    /// Whether a drag was live before the bar drew this frame. An Escape in
    /// the frame of the release cancels the drag before it is drawn, so the
    /// bar then reports none.
    pub(super) before_bar: TabBarDragState,
    /// What the bar reported after drawing: a live drag, or a cancelled one
    /// whose press is still held.
    pub(super) drawn: TabBarDragState,
}

impl TabDrag {
    /// Sample before a shown tab bar draws. A hidden bar is not to be asked:
    /// it cannot end a drag, so one it was hidden under is still recorded.
    pub(super) const fn before_bar(win: &PerWindowState) -> TabBarDragState {
        if win.dragging_tab.is_some() {
            TabBarDragState::Dragging
        } else {
            TabBarDragState::Idle
        }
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

/// Who has the keyboard first: an overlay, or a pane's search bar and
/// command-history palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneListPrecedence {
    /// The overlay does: the palette is left without the keyboard.
    Overlay,
    /// The pane's does: the overlay yields, and is hidden while either is open.
    PaneList,
}

/// Whether something that takes the keyboard covered an overlay that yields
/// to it, or a pane's command-history palette, at the start of the frame.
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

    /// Whether this overlay or a pane's own list has the keyboard first.
    const fn pane_list_precedence(self) -> PaneListPrecedence {
        match self {
            Self::ConsentPrompt
            | Self::TabRenameEditor
            | Self::TabGroupEditor
            | Self::SaveLayoutPrompt
            | Self::About
            | Self::Welcome => PaneListPrecedence::Overlay,
            Self::PresetPicker | Self::LayoutPicker => PaneListPrecedence::PaneList,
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

    /// Whether an overlay that has the keyboard ahead of the command-history
    /// palette is open. Sample it before any of them draws this frame (see
    /// [`OverlayCover`]) and pass it to [`Self::focused_palette_input`].
    pub(super) fn palette_cover(&self, win: &PerWindowState) -> OverlayCover {
        let open = WindowOverlay::ALL.into_iter().any(|overlay| {
            overlay.pane_list_precedence() == PaneListPrecedence::Overlay
                && self.overlay_state(win, overlay) == OverlayState::Open
        });
        if open {
            OverlayCover::Covered
        } else {
            OverlayCover::Clear
        }
    }

    /// Whether the focused pane's command-history palette has the keyboard
    /// this frame. It does not while a menu dropdown or the tab bar's popup is
    /// open (`menu`, `tab_popup`, as drawn earlier this frame), while an
    /// overlay ahead of it is open or a tab is dragged, or in the frame that
    /// ends either (`at_frame_start`, `drag`): a consent prompt and a drag
    /// read Enter and Escape without removing them, so the palette would act
    /// on the key that answered the one or cancelled the other.
    pub(super) fn focused_palette_input(
        &self,
        win: &PerWindowState,
        at_frame_start: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
        drag: TabDrag,
    ) -> ListInput {
        if at_frame_start == OverlayCover::Covered
            || menu == MenuDropdown::Open
            || tab_popup == TabBarPopup::Open
            || drag.before_bar == TabBarDragState::Dragging
            || drag.drawn == TabBarDragState::Dragging
            || self.palette_cover(win) == OverlayCover::Covered
        {
            ListInput::Leaves
        } else {
            ListInput::Takes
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
    use std::collections::{HashMap, VecDeque};

    use egui::{Pos2, Rect};

    use super::*;
    use crate::gui::command_history::{
        HistorySources, PaletteAction, show_command_history_palette,
    };
    use crate::gui::consent::ConsentOutcome;
    use crate::gui::terminal::input::PaneFocus;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::view_state::CommandHistoryState;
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
                    scope: crate::gui::close_guard::CloseScope::Pane(
                        crate::gui::panes::PaneId::first(),
                    ),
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

    // ── the command-history palette under a window overlay ──────────

    /// What one frame's consent prompt and palette decided.
    #[derive(Debug, PartialEq, Eq)]
    struct Decided {
        prompt: ConsentOutcome,
        palette: PaletteAction,
    }

    /// One frame of a window whose active pane has the palette open, in the
    /// order `App::update` runs it: sample, draw the consent prompt, then draw
    /// the palette.
    fn palette_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
        events: Vec<egui::Event>,
    ) -> Decided {
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let seed = vec!["ls".to_owned()];
        let (recent, texts) = (VecDeque::new(), HashMap::new());
        let mut decided = Decided {
            prompt: ConsentOutcome::Idle,
            palette: PaletteAction::None,
        };
        let output = ctx.run_ui(raw, |ui| {
            let at_frame_start = gui.palette_cover(win);
            decided.prompt = win.consent.show(ui.ctx());
            let no_drag = TabDrag {
                before_bar: TabBarDragState::Idle,
                drawn: TabBarDragState::Idle,
            };
            let input = gui.focused_palette_input(win, at_frame_start, menu, tab_popup, no_drag);
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("the active tab has an active pane");
            decided.palette = show_command_history_palette(
                ui,
                &mut pane.view_state.command_history,
                screen,
                pane.id,
                input.for_pane(PaneFocus::Active),
                HistorySources {
                    seed: Some(&seed),
                    recent: &recent,
                    texts: &texts,
                },
            );
        });
        output.drop_without_applying_deltas();
        decided
    }

    fn key(key: egui::Key) -> Vec<egui::Event> {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect()
    }

    fn plain_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Decided {
        palette_frame(
            ctx,
            gui,
            win,
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            events,
        )
    }

    fn palette_state(win: &mut PerWindowState) -> &mut CommandHistoryState {
        &mut win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane")
            .view_state
            .command_history
    }

    /// A window with the palette open and settled.
    fn palette_window() -> (egui::Context, FreminalGui, PerWindowState) {
        let (gui, mut win) = quiet_window();
        palette_state(&mut win).open();
        let ctx = egui::Context::default();
        for _ in 0..2 {
            plain_frame(&ctx, &gui, &mut win, Vec::new());
        }
        (ctx, gui, win)
    }

    const INSERTS: &str = "ls";

    #[test]
    fn a_palette_with_nothing_over_it_takes_the_keyboard() {
        let (ctx, gui, mut win) = palette_window();
        let got = plain_frame(&ctx, &gui, &mut win, key(egui::Key::Enter));
        assert_eq!(got.palette, PaletteAction::Submit(INSERTS.to_owned()));
    }

    #[test]
    fn the_enter_that_answers_a_prompt_inserts_nothing() {
        let (ctx, gui, mut win) = palette_window();
        // Broadcast is the prompt a plain Enter confirms.
        win.consent
            .open_broadcast(crate::gui::consent::BroadcastPrompt {
                tab_id: win.tabs.active_tab().id,
                pane_count: 2,
            });
        plain_frame(&ctx, &gui, &mut win, Vec::new());

        let got = plain_frame(&ctx, &gui, &mut win, key(egui::Key::Enter));
        assert!(
            matches!(got.prompt, ConsentOutcome::Confirmed(_)),
            "{got:?}"
        );
        assert_eq!(got.palette, PaletteAction::None);
        assert!(!win.consent.is_open());

        let got = plain_frame(&ctx, &gui, &mut win, key(egui::Key::Enter));
        assert_eq!(got.palette, PaletteAction::Submit(INSERTS.to_owned()));
    }

    #[test]
    fn the_escape_that_cancels_a_prompt_leaves_the_palette_open() {
        let (ctx, mut gui, mut win) = palette_window();
        open(&mut gui, &mut win, WindowOverlay::ConsentPrompt);
        plain_frame(&ctx, &gui, &mut win, Vec::new());

        let got = plain_frame(&ctx, &gui, &mut win, key(egui::Key::Escape));
        assert!(
            matches!(got.prompt, ConsentOutcome::Cancelled(_)),
            "{got:?}"
        );
        assert_eq!(got.palette, PaletteAction::None);
    }

    #[test]
    fn a_menu_or_the_tab_bar_popup_leaves_the_palette_inert() {
        for (menu, tab_popup) in [
            (MenuDropdown::Open, TabBarPopup::Closed),
            (MenuDropdown::Closed, TabBarPopup::Open),
        ] {
            let (ctx, gui, mut win) = palette_window();
            for pressed in [egui::Key::Enter, egui::Key::Escape] {
                let got = palette_frame(&ctx, &gui, &mut win, menu, tab_popup, key(pressed));
                assert_eq!(got.palette, PaletteAction::None, "{menu:?} {tab_popup:?}");
            }
        }
    }

    #[test]
    fn a_dialog_leaves_the_palette_inert_and_the_hidden_lists_do_not() {
        for overlay in WindowOverlay::ALL {
            let (ctx, mut gui, mut win) = palette_window();
            open(&mut gui, &mut win, overlay);
            // The prompt is not drawn here; only the palette's share is asked.
            let consent = std::mem::take(&mut win.consent);
            plain_frame(&ctx, &gui, &mut win, Vec::new());
            let events = if overlay == WindowOverlay::ConsentPrompt {
                win.consent = consent;
                plain_frame(&ctx, &gui, &mut win, Vec::new());
                vec![egui::Event::Text("x".to_owned())]
            } else {
                key(egui::Key::Enter)
            };
            let got = plain_frame(&ctx, &gui, &mut win, events);
            // The pickers yield to the palette, so they are not drawn while it
            // is open and it must keep the keyboard.
            let expected = match overlay {
                WindowOverlay::PresetPicker | WindowOverlay::LayoutPicker => {
                    PaletteAction::Submit(INSERTS.to_owned())
                }
                _ => PaletteAction::None,
            };
            assert_eq!(got.palette, expected, "{overlay:?}");
        }
    }

    #[test]
    fn typing_under_a_dialog_does_not_reach_the_palettes_filter() {
        let (ctx, mut gui, mut win) = palette_window();
        open(&mut gui, &mut win, WindowOverlay::ConsentPrompt);
        plain_frame(&ctx, &gui, &mut win, Vec::new());
        plain_frame(
            &ctx,
            &gui,
            &mut win,
            vec![egui::Event::Text("x".to_owned())],
        );
        assert_eq!(palette_state(&mut win).list.query, "");
    }

    // ── the palette during a tab drag ───────────────────────────────

    /// A window of three tabs whose active pane has the palette open, and a
    /// tab picked up in its bar. Returns where the pointer now is.
    fn dragging_window() -> (egui::Context, FreminalGui, PerWindowState, Pos2) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[3]);
        let _ = gui.welcome.dismiss();
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        for (tab, title) in win.tabs.iter_mut().zip(["tab-a", "tab-b", "tab-c"]) {
            let pane = tab.active_pane_mut().expect("the tab has an active pane");
            title.clone_into(&mut pane.title);
        }
        palette_state(&mut win).open();
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        for _ in 0..2 {
            shown = bar_and_palette_frame(&ctx, &gui, &mut win, Vec::new()).labels;
        }
        let press = shown
            .iter()
            .find(|(text, _)| text == "tab-b")
            .map(|&(_, at)| at)
            .expect("the second tab is drawn");
        let held = press + egui::vec2(12.0, 0.0);
        for events in [
            vec![egui::Event::PointerMoved(press)],
            vec![button(press, true)],
            vec![egui::Event::PointerMoved(held)],
        ] {
            bar_and_palette_frame(&ctx, &gui, &mut win, events);
        }
        assert!(win.dragging_tab.is_some(), "setup: a tab is picked up");
        (ctx, gui, win, held)
    }

    /// What one frame with the tab bar and the palette showed and decided.
    struct BarAndPalette {
        palette: PaletteAction,
        labels: Vec<(String, Pos2)>,
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// One frame as `App::update` orders it: sample, draw the tab bar, then
    /// draw the palette well below it.
    fn bar_and_palette_frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> BarAndPalette {
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let seed = vec!["ls".to_owned()];
        let (recent, texts) = (VecDeque::new(), HashMap::new());
        let status_look = crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
        let mut palette = PaletteAction::None;
        let output = ctx.run_ui(raw, |ui| {
            let at_frame_start = gui.palette_cover(win);
            let before_bar = TabDrag::before_bar(win);
            let bar = gui.show_tab_bar(win, ui, &status_look);
            let drag = TabDrag {
                before_bar,
                drawn: bar.drag,
            };
            let input = gui.focused_palette_input(
                win,
                at_frame_start,
                MenuDropdown::Closed,
                bar.popup,
                drag,
            );
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("the active tab has an active pane");
            palette = show_command_history_palette(
                ui,
                &mut pane.view_state.command_history,
                screen.with_min_y(200.0),
                pane.id,
                input.for_pane(PaneFocus::Active),
                HistorySources {
                    seed: Some(&seed),
                    recent: &recent,
                    texts: &texts,
                },
            );
        });
        let labels = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()).center(),
                )),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        BarAndPalette { palette, labels }
    }

    #[test]
    fn the_escape_that_cancels_a_drag_leaves_the_palette_open() {
        let (ctx, gui, mut win, held) = dragging_window();
        let got = bar_and_palette_frame(&ctx, &gui, &mut win, key(egui::Key::Escape));
        assert_eq!(win.dragging_tab, None, "the drag is cancelled");
        assert_eq!(got.palette, PaletteAction::None);
        // The press the drag held is still down.
        let got = bar_and_palette_frame(&ctx, &gui, &mut win, key(egui::Key::Escape));
        assert_eq!(got.palette, PaletteAction::None);

        // With the press released the palette has the keyboard again.
        bar_and_palette_frame(&ctx, &gui, &mut win, vec![button(held, false)]);
        bar_and_palette_frame(&ctx, &gui, &mut win, Vec::new());
        let got = bar_and_palette_frame(&ctx, &gui, &mut win, key(egui::Key::Escape));
        assert_eq!(got.palette, PaletteAction::Close);
    }

    #[test]
    fn an_escape_in_the_frame_of_the_release_leaves_the_palette_open() {
        let (ctx, gui, mut win, held) = dragging_window();
        let mut events = vec![button(held, false)];
        events.extend(key(egui::Key::Escape));
        let got = bar_and_palette_frame(&ctx, &gui, &mut win, events);
        assert_eq!(got.palette, PaletteAction::None);
    }

    #[test]
    fn enter_during_a_drag_inserts_nothing() {
        let (ctx, gui, mut win, _held) = dragging_window();
        let got = bar_and_palette_frame(&ctx, &gui, &mut win, key(egui::Key::Enter));
        assert_eq!(got.palette, PaletteAction::None);
    }
}
