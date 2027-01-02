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
//! A pane's search bar and command-history list are listed apart, in
//! [`PaneSurface`], because each pane has its own.
//!
//! # Who has the keyboard
//!
//! [`FreminalGui::keyboard_owner`] answers that for a frame with one
//! [`KeyboardOwner`]. The command-history list and the search bar take keys
//! only when it names them ([`KeyboardOwner::input_of`]), the filterable
//! lists (presets, layouts and the command palette) only when it names them
//! ([`FreminalGui::yielding_overlay_cover`]), and it holds every terminal
//! back while something that belongs to no pane has the keyboard
//! ([`KeyboardOwner::holds_every_terminal`]).
//!
//! Outside it: the dialogs and editors are drawn whenever they are open, and a
//! pane's right-click menu holds that pane's terminal back through the
//! terminal widget without being named here.
//!
//! # A covered dialog
//!
//! The tab rename editor, the tab group editor and the Save Layout prompt are
//! covered while an overlay of higher priority is open
//! ([`FreminalGui::dialog_cover`]). A covered one is drawn disabled: it reads
//! no keys, ignores clicks, and does not take the lack of focus for the user
//! leaving it.
//!
//! One key also serves one dialog among those three, the menus of the menu and
//! tab bars, and a tab drag. Each takes the `Enter` or `Escape` that is its own
//! out of the frame's events, so that nothing drawn later acts on it too: an
//! open menu takes both, and what ranks above the menus is kept from them while
//! they draw. The three dialogs also act on a first press only, so that a key
//! still held as one closes does nothing to the next; a menu and a tab drag do
//! not tell a repeat from a press. The terminal is unaffected: it reads the
//! frame's raw events.
//!
//! The other overlays do not all follow that. A consent prompt reads its keys
//! and leaves them in the events. Every prompt but the protocol one counts a
//! repeated `Escape`, and the close and paste prompts a repeated `Enter` too.
//! The filterable lists and the command-history list take their keys out, but
//! act on a repeated `Escape`; so does the search bar, which leaves it in.
//!
//! Letters typed while a menu is open over the Save Layout prompt go into the
//! name, since the menu uses none.

use freminal_windowing::KeypadKeyUse;

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarDragState, TabBarPopup};
use super::group_editor::editor_layer;
use super::menu::{ABOUT_TITLE, SAVE_LAYOUT_TITLE};
use super::panes::PaneId;
use super::select_list::ListInput;
use super::toast::click_area_layer;
use super::view_state::ViewState;
use super::welcome::WINDOW_TITLE as WELCOME_TITLE;
use super::window::PerWindowState;

/// Declare an enum from one list, so that a variant
/// cannot exist without its place in `ALL`. A surface left out would open
/// without taking the keyboard, and its typing would go to the shell.
macro_rules! listed_enum {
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
            /// Every variant, in the order declared.
            $visibility const ALL: [Self; [$(stringify!($variant)),+].len()] =
                [$(Self::$variant),+];
        }
    };
}

listed_enum! {
    /// A dialog or in-window text editor that takes the keyboard, highest
    /// priority first.
    ///
    /// An overlay that yields does so only to the ones before it. One order
    /// for all of them is what keeps two overlays from each yielding to the
    /// other, which would hide both while they still held the keyboard.
    ///
    /// Yielding is each overlay's own choice: only the filterable lists do
    /// (the presets, the layouts and the command palette), and the others are
    /// drawn whenever they are open.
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
        /// The command palette. It closes rather than hides when something it
        /// yields to is open (see [`super::command_palette`]).
        CommandPalette,
    }
}

listed_enum! {
    /// A surface each pane has its own of, that takes the keyboard.
    ///
    /// When a pane has several open, the one opened last has it
    /// ([`Self::open`]).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub(super) enum PaneSurface {
        /// The scrollback search bar.
        #[default]
        SearchBar,
        /// The command-history list.
        CommandHistory,
        /// Hints mode. It is drawn in the pane's own layer.
        Hints,
    }
}

impl PaneSurface {
    /// Open this surface in the pane of `view`, or bring it forward if it is
    /// open already. Every way of opening one goes through here.
    pub(super) fn open(self, view: &mut ViewState) {
        match self {
            Self::SearchBar => view.search_state.is_open = true,
            Self::CommandHistory => view.command_history.open(),
            Self::Hints => view.hints.open(),
        }
        view.last_opened_surface = self;
    }

    /// Whether this surface is open in the pane of `view`.
    pub(super) const fn state(self, view: &ViewState) -> OverlayState {
        OverlayState::from_open(match self {
            Self::SearchBar => view.search_state.is_open,
            Self::CommandHistory => view.command_history.is_open,
            Self::Hints => view.hints.is_open(),
        })
    }

    /// The open surface of `view` that is ahead of the others.
    fn in_front(view: &ViewState) -> Option<Self> {
        let open = |surface: &Self| surface.state(view) == OverlayState::Open;
        Some(view.last_opened_surface)
            .filter(open)
            .or_else(|| Self::ALL.into_iter().find(open))
    }

    /// The identity of the egui area this surface of `pane` is drawn in.
    pub(super) fn area_id(self, pane: PaneId) -> egui::Id {
        egui::Id::unique(match self {
            Self::SearchBar => "search_overlay",
            Self::CommandHistory => "command_history_overlay",
            // No area has this identity, so nothing is found over it.
            Self::Hints => "hints_overlay",
        })
        .with(pane)
    }

    /// The egui layer this surface of `pane` is drawn in.
    fn layer(self, pane: PaneId) -> egui::LayerId {
        egui::LayerId::new(egui::Order::Foreground, self.area_id(pane))
    }
}

/// Who has the keyboard in a frame. See [`FreminalGui::keyboard_owner`].
///
/// **Dialogs and editors do not ask this.** Each reads keys whenever it is
/// open and, where it has a field or buttons to protect, not covered
/// ([`FreminalGui::dialog_cover`]). [`Self::Overlay`] is worked out to agree
/// with that, not the other way round. The panes' search bars and history
/// lists, and the filterable lists, do ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyboardOwner {
    /// An open dialog, editor or filterable list.
    Overlay(WindowOverlay),
    /// A menu-bar dropdown.
    Menu,
    /// The tab bar's popup. An editor in the bar that is still open is an
    /// [`Self::Overlay`].
    TabBarPopup,
    /// A tab being dragged, or cancelled with its press still held.
    TabDrag,
    /// A dialog that was open when the frame began and has closed since: the
    /// key that answered it is still in the frame's input.
    ClosingOverlay(WindowOverlay),
    /// A tab drag that ends in this frame, likewise.
    EndingTabDrag,
    /// A surface of one pane.
    Pane(PaneId, PaneSurface),
    /// The terminal of the focused pane.
    Terminal(PaneId),
}

/// Forget hints mode in every pane of `win` but the focused one of the active
/// tab, where it has not been drawn yet. Kept, it would open whenever the pane
/// came back and take the keys typed then. A tab switch and then the shortcut,
/// in one frame, asks for it in the pane that is now focused, so that one is
/// left alone.
fn drop_unseen_hint_requests(win: &mut PerWindowState) {
    let active_tab = win.tabs.active_index();
    for (index, tab) in win.tabs.iter_mut().enumerate() {
        let focused = (index == active_tab).then_some(tab.active_pane);
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for pane in panes {
            if Some(pane.id) != focused {
                pane.view_state.hints.drop_request();
            }
        }
    }
}

impl KeyboardOwner {
    /// What `surface` of `pane` may do with the keyboard.
    pub(super) fn input_of(self, pane: PaneId, surface: PaneSurface) -> ListInput {
        if self == Self::Pane(pane, surface) {
            ListInput::Takes
        } else {
            ListInput::Leaves
        }
    }

    /// Whether this owner holds every pane's terminal back.
    ///
    /// Not a closing owner: the frame in which something closes is held by
    /// [`FreminalGui::hold_terminals`] or by the terminal widget, not by who
    /// has the keyboard. Nor a pane's surface, which holds back its own pane
    /// only, in the widget.
    pub(super) const fn holds_every_terminal(self) -> bool {
        match self {
            Self::Overlay(_) | Self::Menu | Self::TabBarPopup | Self::TabDrag => true,
            Self::ClosingOverlay(_) | Self::EndingTabDrag | Self::Pane(..) | Self::Terminal(_) => {
                false
            }
        }
    }
}

/// How every terminal of a window is held back in a frame. See
/// [`FreminalGui::hold_terminals`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalHold {
    /// Not held.
    Free,
    /// Held, and the widget holds the frame after the cause ends as well.
    Held,
    /// Held in this frame and no longer: an overlay that was open as the
    /// frame began has closed.
    HeldForThisFrame,
}

/// What [`FreminalGui::keyboard_owner`] cannot read from the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct KeyboardSamples {
    /// [`FreminalGui::overlay_ahead_of_panes`] as the frame began, before any
    /// dialog drew.
    pub(super) held: Option<WindowOverlay>,
    /// The menu bar's dropdown, as drawn this frame.
    pub(super) menu: MenuDropdown,
    /// The tab bar's popup, as drawn this frame.
    pub(super) tab_popup: TabBarPopup,
    /// A tab drag.
    pub(super) drag: TabDrag,
}

/// Whether the pointer at some position is on a pane, or on something drawn
/// over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerReach {
    /// On the pane or one of its own surfaces, or on no layer at all.
    Reaches,
    /// On a dialog, or on another pane's surface.
    Covered,
}

/// Whether the pointer at `pos` reaches `pane`, so that a click or a hover
/// there may focus it. `pos` inside the pane's rectangle is the caller's to
/// check.
pub(super) fn pointer_reach(
    ctx: &egui::Context,
    pos: Option<egui::Pos2>,
    pane: PaneId,
) -> PointerReach {
    let Some(layer) = pos.and_then(|pos| ctx.layer_id_at(pos)) else {
        return PointerReach::Reaches;
    };
    let own = PaneSurface::ALL
        .into_iter()
        .any(|surface| surface.layer(pane) == layer);
    if layer.order == egui::Order::Background || own {
        PointerReach::Reaches
    } else {
        PointerReach::Covered
    }
}

/// Where the primary button went down in this frame, if it did. The pointer
/// may have left that position by the end of the frame.
pub(super) fn primary_press_position(ctx: &egui::Context) -> Option<egui::Pos2> {
    ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } => Some(*pos),
            _ => None,
        })
    })
}

/// The surface of `pane` that a primary press of this frame is on, by the layer
/// under it: a dialog, menu or picker drawn over the surface takes the press.
pub(super) fn pressed_surface(ctx: &egui::Context, pane: PaneId) -> Option<PaneSurface> {
    let at = primary_press_position(ctx)?;
    let layer = ctx.layer_id_at(at)?;
    PaneSurface::ALL
        .into_iter()
        .find(|surface| surface.layer(pane) == layer)
}

/// Focus `pane`, if it is not the focused one, when this frame presses one of
/// its surfaces, and put that surface ahead of the pane's others so that it
/// gets the keyboard. The press may be on a part of the surface that hangs over
/// a neighbour.
pub(super) fn focus_pressed_surface(ctx: &egui::Context, win: &mut PerWindowState, pane: PaneId) {
    if win.tabs.active_tab().active_pane == pane {
        return;
    }
    let Some(surface) = pressed_surface(ctx, pane) else {
        return;
    };
    if let Some(found) = win.tabs.active_tab_mut().pane_tree.find_mut(pane) {
        found.view_state.last_opened_surface = surface;
    }
    win.focus_pane_in_active_tab(pane);
}

/// The egui layer of a window titled `title` that takes the keyboard. Its
/// drawing code and [`FreminalGui::raise_keyboard_owner`] both use it.
///
/// `Foreground` is the order of the panes' search bars and history lists, so
/// that whatever has the keyboard can be drawn above them. The identity is
/// the one egui gives a window of that title.
pub(super) fn window_layer(title: &str) -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(Some(title)))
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

/// What the tab bar says of a tab drag.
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

/// What [`take_held_repeats`] found of a held `Escape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldEscape {
    /// An auto-repeat of it was in the input. egui drops the focus on one,
    /// which the field that had it must undo.
    Repeated,
    /// None was.
    Absent,
}

/// Take the auto-repeats of a held `Enter` or `Escape` out of this frame's
/// events, so that only a first press acts.
pub(super) fn take_held_repeats(input: &mut egui::InputState) -> HeldEscape {
    let mut escape = HeldEscape::Absent;
    input.events.retain(|event| match event {
        egui::Event::Key {
            key: key @ (egui::Key::Enter | egui::Key::Escape),
            pressed: true,
            repeat: true,
            ..
        } => {
            if *key == egui::Key::Escape {
                escape = HeldEscape::Repeated;
            }
            false
        }
        _ => true,
    });
    escape
}

/// Whether `event` puts text into a focused field.
pub(super) const fn is_typed_text(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Ime(egui::ImeEvent::Commit(_))
    )
}

/// Whether `event` is a press of `wanted`.
fn is_press_of(event: &egui::Event, wanted: egui::Key) -> bool {
    matches!(event, egui::Event::Key { key, pressed: true, .. } if *key == wanted)
}

/// Take the presses of `key` out of this frame's events: it has been acted on,
/// and nothing drawn later is to act on it too.
pub(super) fn take_presses(input: &mut egui::InputState, key: egui::Key) {
    input.events.retain(|event| !is_press_of(event, key));
}

/// [`take_presses`], for an editor that closes on `key`: the text ahead of the
/// press went into its field, so that is taken too. What follows the press is
/// left for whatever has the keyboard next.
pub(super) fn take_presses_and_text_before(input: &mut egui::InputState, key: egui::Key) {
    let mut ahead = input
        .events
        .iter()
        .position(|event| is_press_of(event, key))
        .unwrap_or(0);
    input.events.retain(|event| {
        let before = ahead > 0;
        ahead = ahead.saturating_sub(1);
        !(is_press_of(event, key) || (before && is_typed_text(event)))
    });
}

/// Take this frame's text out of its events, for an editor that has read it and
/// closes.
pub(super) fn take_typed_text(input: &mut egui::InputState) {
    input.events.retain(|event| !is_typed_text(event));
}

/// Drop the space that a press of `Space` types, where that press chose a menu
/// entry which opens an editor: it is not input for the editor. The rest of the
/// frame's events are left as they are.
pub(super) fn drop_space_of_press(input: &mut egui::InputState) {
    let Some(press) = input
        .events
        .iter()
        .position(|event| is_press_of(event, egui::Key::Space))
    else {
        return;
    };
    let typed = input
        .events
        .iter()
        .skip(press)
        .position(|event| matches!(event, egui::Event::Text(text) if text == " "));
    if let Some(after) = typed {
        input.events.remove(press + after);
    }
}

/// Key presses kept out of a frame's events while a menu draws, each with the
/// place it was in.
#[must_use = "they are to be put back with `restore_keys`"]
pub(super) struct WithheldKeys(Vec<(usize, egui::Event)>);

/// Keep the presses of the keys that belong to something ranking above the
/// menus out of this frame's events, so that no menu or bar button acts on
/// them: a prompt has `Enter`, `Escape` and `Space` (which presses a focused
/// button as `Enter` does), a tab drag has `Escape`. [`restore_keys`] puts them
/// back. The text a `Space` types is left where it is.
pub(super) fn withhold_from_menus(
    input: &mut egui::InputState,
    win: &PerWindowState,
) -> WithheldKeys {
    let above: &[egui::Key] = if win.consent.is_open() {
        &[egui::Key::Enter, egui::Key::Escape, egui::Key::Space]
    } else if win.dragging_tab.is_some() {
        &[egui::Key::Escape]
    } else {
        &[]
    };
    let mut withheld = Vec::new();
    let mut at = 0;
    input.events.retain(|event| {
        let kept = !above.iter().any(|&key| is_press_of(event, key));
        if !kept {
            withheld.push((at, event.clone()));
        }
        at += 1;
        kept
    });
    WithheldKeys(withheld)
}

/// Put back what [`withhold_from_menus`] kept out.
pub(super) fn restore_keys(input: &mut egui::InputState, withheld: WithheldKeys) {
    for (at, event) in withheld.0 {
        input.events.insert(at.min(input.events.len()), event);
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

/// Who has the keyboard first: an overlay, or a pane's surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneListPrecedence {
    /// The overlay does: the palette is left without the keyboard.
    Overlay,
    /// The pane's does: the overlay yields, and is hidden while either is open.
    PaneList,
}

/// Whether something that takes the keyboard covers an overlay.
///
/// For an overlay that yields, sample it before any dialog or editor is drawn
/// ([`FreminalGui::overlay_cover`]), because those clear their own state while
/// they draw (Escape closes the Save Layout prompt and the tab rename editor in
/// the same frame). Reading the live state after they ran would let the
/// yielding overlay take that same Escape and close with them.
///
/// A dialog or editor asks as it is drawn ([`FreminalGui::dialog_cover`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverlayCover {
    /// Something it gives way to is open.
    Covered,
    /// Nothing it gives way to is open.
    Clear,
}

impl OverlayCover {
    /// Whether the text field of a dialog with this cover has the keyboard.
    pub(super) const fn field_input(self) -> ListInput {
        match self {
            Self::Clear => ListInput::Takes,
            Self::Covered => ListInput::Leaves,
        }
    }

    /// This cover, or [`Self::Covered`] while a tab is dragged and in the
    /// frame that ends the drag: `Enter` would act on a list the user is not
    /// looking at.
    pub(super) fn with_drag(self, drag: TabDrag) -> Self {
        if drag.before_bar == TabBarDragState::Dragging || drag.drawn == TabBarDragState::Dragging {
            Self::Covered
        } else {
            self
        }
    }
}

impl WindowOverlay {
    /// How the chrome damage decision learns of this overlay.
    const fn presence_source(self) -> PresenceSource {
        match self {
            Self::SaveLayoutPrompt
            | Self::About
            | Self::Welcome
            | Self::PresetPicker
            | Self::LayoutPicker
            | Self::CommandPalette => PresenceSource::Sampled,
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
            Self::PresetPicker | Self::LayoutPicker | Self::CommandPalette => {
                PaneListPrecedence::PaneList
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
            WindowOverlay::CommandPalette => win.command_palette.is_open(),
        })
    }

    /// Whether any overlay is open. While true the terminal must release
    /// keyboard focus and ignore input (`ui_overlay_open`).
    pub(super) fn modal_open(&self, win: &PerWindowState) -> bool {
        WindowOverlay::ALL
            .into_iter()
            .any(|overlay| self.overlay_state(win, overlay) == OverlayState::Open)
    }

    /// Whether any overlay is open as a frame begins, for
    /// [`Self::hold_terminals`]. Sample it before any of them draws.
    pub(super) fn overlays_as_frame_begins(&self, win: &PerWindowState) -> OverlayState {
        OverlayState::from_open(self.modal_open(win))
    }

    /// Make ready for the panes of `win` to be drawn, once everything drawn
    /// before them has acted: forget hints mode where it was asked for in a
    /// pane that has left the screen since, and say how every terminal is held
    /// back ([`Self::hold_terminals`]).
    pub(super) fn ready_terminals(
        &self,
        win: &mut PerWindowState,
        keyboard: KeyboardOwner,
        at_start: OverlayState,
    ) -> TerminalHold {
        drop_unseen_hint_requests(win);
        self.hold_terminals(win, keyboard, at_start)
    }

    /// How every terminal of `win` is held back in this frame, asked once
    /// every dialog and list has drawn. [`TerminalHold::Held`] while something
    /// that belongs to no pane has the keyboard or an overlay is open.
    ///
    /// Otherwise, an overlay that was open as the frame began has closed in
    /// it, and the frame's input still holds the text and keys it acted on. A
    /// list opened by its shortcut and answered in its first frame has had no
    /// earlier frame to hold the terminals. That frame alone is held, so that
    /// what is typed in the next one arrives.
    pub(super) fn hold_terminals(
        &self,
        win: &PerWindowState,
        keyboard: KeyboardOwner,
        at_start: OverlayState,
    ) -> TerminalHold {
        if keyboard.holds_every_terminal() || self.modal_open(win) {
            TerminalHold::Held
        } else if at_start == OverlayState::Open {
            TerminalHold::HeldForThisFrame
        } else {
            TerminalHold::Free
        }
    }

    /// Who a keypad key pressed in `win` is for, asked between frames.
    ///
    /// Nothing is sampled for it. An overlay, a pane's surface and its
    /// right-click menu are open in the state they live in, and every menu of
    /// the menu bar and the tab bar is an egui popup, which `ctx` knows of.
    /// All of that is as the last frame left it. A menu that opens in the
    /// coming frame may come after a key queued raw for it, which is dropped
    /// there as the menu holds the terminals back.
    pub(super) fn keypad_key_use_in(
        &self,
        win: &PerWindowState,
        ctx: &egui::Context,
    ) -> KeypadKeyUse {
        let context_menu_open = win
            .tabs
            .active_tab()
            .active_pane()
            .is_some_and(|pane| pane.view_state.context_menu_pos.is_some());
        if self.modal_open(win)
            || pane_overlay_open(win)
            || context_menu_open
            || egui::Popup::is_any_open(ctx)
        {
            KeypadKeyUse::Interface
        } else {
            KeypadKeyUse::Raw
        }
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

    /// Whether `dialog`, a dialog or editor being drawn now, is covered by an
    /// overlay of higher priority.
    pub(super) fn dialog_cover(&self, win: &PerWindowState, dialog: WindowOverlay) -> OverlayCover {
        if self.higher_priority_overlay_open(win, dialog) {
            OverlayCover::Covered
        } else {
            OverlayCover::Clear
        }
    }

    /// Sample whether anything `overlay` yields to is open: an overlay of
    /// higher priority, or a search bar or history list of the focused pane.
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

    /// The first open overlay that has the keyboard ahead of every pane's
    /// surface. Sample it before any of them draws this frame, for
    /// [`KeyboardSamples::held`].
    pub(super) fn overlay_ahead_of_panes(&self, win: &PerWindowState) -> Option<WindowOverlay> {
        self.first_open(win, PaneListPrecedence::Overlay)
    }

    fn first_open(
        &self,
        win: &PerWindowState,
        precedence: PaneListPrecedence,
    ) -> Option<WindowOverlay> {
        WindowOverlay::ALL.into_iter().find(|overlay| {
            overlay.pane_list_precedence() == precedence
                && self.overlay_state(win, *overlay) == OverlayState::Open
        })
    }

    /// Who has the keyboard in `win`, the first of:
    ///
    /// - an open dialog or editor, a menu, the tab bar's popup, a tab drag;
    /// - a dialog, an editor or a drag that is ending in this frame;
    /// - a surface of the focused pane;
    /// - an open filterable list;
    /// - the focused pane's terminal.
    ///
    /// A pane a zoom hides draws nothing, so its surfaces are passed over.
    ///
    /// The group editor is drawn by the tab bar, which reports its popup open
    /// in the frame the editor closes, as that frame painted it. That report
    /// does not count as a popup here: the editor is ending, and holds that
    /// frame alone, so that what is typed in the next one arrives. A popup
    /// opened in that same frame is covered by it, and its own report in the
    /// frames after holds those.
    pub(super) fn keyboard_owner(
        &self,
        win: &PerWindowState,
        samples: KeyboardSamples,
    ) -> KeyboardOwner {
        if let Some(overlay) = self.overlay_ahead_of_panes(win) {
            return KeyboardOwner::Overlay(overlay);
        }
        if samples.menu == MenuDropdown::Open {
            return KeyboardOwner::Menu;
        }
        // An editor that is still open was returned above, so one that was open
        // as the frame began has closed.
        if samples.tab_popup == TabBarPopup::Open
            && samples.held != Some(WindowOverlay::TabGroupEditor)
        {
            return KeyboardOwner::TabBarPopup;
        }
        if samples.drag.drawn == TabBarDragState::Dragging {
            return KeyboardOwner::TabDrag;
        }
        if let Some(overlay) = samples.held {
            return KeyboardOwner::ClosingOverlay(overlay);
        }
        if samples.drag.before_bar == TabBarDragState::Dragging {
            return KeyboardOwner::EndingTabDrag;
        }
        if let Some((pane, surface)) = focused_surface(win) {
            return KeyboardOwner::Pane(pane, surface);
        }
        if let Some(list) = self.first_open(win, PaneListPrecedence::PaneList) {
            return KeyboardOwner::Overlay(list);
        }
        KeyboardOwner::Terminal(win.tabs.active_tab().active_pane)
    }

    /// Draw whatever has the keyboard above what it overlaps: a dialog or
    /// editor, a filterable list, or a pane's search bar or history list. What
    /// is seen on top is then what gets the keys and the clicks. A toast is
    /// painted above all of them, so its click area goes above them too.
    ///
    /// Call once, at the **end** of the frame, after every change of focus
    /// and after the toasts are drawn. egui resolves a frame's clicks against
    /// the order the previous frame ended with, so a change of owner raised
    /// here gets the next click.
    pub(super) fn raise_keyboard_owner(
        &self,
        ctx: &egui::Context,
        win: &PerWindowState,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
        drag: TabBarDragState,
    ) {
        // Only what is on screen: raising a layer that is not drawn would
        // leave an invisible area in the pointer's way for a frame. egui
        // puts an area on top by itself in the frame it first appears.
        let on_screen = |layer: &egui::LayerId| ctx.memory(|m| m.areas().is_visible(layer));
        let owner = self
            .owner_layer_to_raise(ctx, win, menu, tab_popup, drag)
            .filter(on_screen);
        if let Some(owner) = owner {
            ctx.move_to_top(owner);
        }
        for index in 0..win.published.chrome_toast_rects().len() {
            let toast = click_area_layer(index);
            ctx.move_to_top(toast);
            // Layers raised in one frame keep the order they had, so raising
            // the toast after the owner does not put it above the owner.
            // Making it the owner's sublayer does.
            if let Some(owner) = owner {
                ctx.set_sublayer(owner, toast);
            }
        }
    }

    /// The layer of what has the keyboard, if it has one and nothing it must
    /// stay under is open: a right-click menu, or a popup such as the list of
    /// a combo box.
    fn owner_layer_to_raise(
        &self,
        ctx: &egui::Context,
        win: &PerWindowState,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
        drag: TabBarDragState,
    ) -> Option<egui::LayerId> {
        let context_menu_open = win
            .tabs
            .active_tab()
            .pane_tree
            .iter_panes()
            .is_ok_and(|panes| {
                panes
                    .iter()
                    .any(|pane| pane.view_state.context_menu_pos.is_some())
            });
        if context_menu_open || egui::Popup::is_any_open(ctx) {
            return None;
        }
        let samples = KeyboardSamples {
            held: None,
            menu,
            tab_popup,
            drag: TabDrag {
                before_bar: TabBarDragState::Idle,
                drawn: drag,
            },
        };
        match self.keyboard_owner(win, samples) {
            KeyboardOwner::Pane(pane, surface) => Some(surface.layer(pane)),
            KeyboardOwner::Overlay(overlay) => self.overlay_layer(win, overlay),
            KeyboardOwner::Menu
            | KeyboardOwner::TabBarPopup
            | KeyboardOwner::TabDrag
            | KeyboardOwner::ClosingOverlay(_)
            | KeyboardOwner::EndingTabDrag
            | KeyboardOwner::Terminal(_) => None,
        }
    }

    /// The layer `overlay` is drawn in, if it is open and has one of its own.
    fn overlay_layer(&self, win: &PerWindowState, overlay: WindowOverlay) -> Option<egui::LayerId> {
        if self.overlay_state(win, overlay) == OverlayState::Closed {
            return None;
        }
        match overlay {
            WindowOverlay::ConsentPrompt => win.consent.layer(),
            // A text field inside the tab bar's own layer, which the panes'
            // surfaces do not share: there is no window of its own to raise.
            WindowOverlay::TabRenameEditor => None,
            WindowOverlay::TabGroupEditor => win
                .group_editor
                .as_ref()
                .map(|editor| editor_layer(editor.group)),
            WindowOverlay::SaveLayoutPrompt => Some(window_layer(SAVE_LAYOUT_TITLE)),
            WindowOverlay::About => Some(window_layer(ABOUT_TITLE)),
            WindowOverlay::Welcome => Some(window_layer(WELCOME_TITLE)),
            WindowOverlay::PresetPicker => win.preset_picker.layer(),
            WindowOverlay::LayoutPicker => win.layout_picker.layer(),
            WindowOverlay::CommandPalette => win.command_palette.layer(),
        }
    }

    /// Whether `overlay`, one that yields, is to stay hidden this frame. It
    /// is drawn only when `at_frame_start` is `Clear` and
    /// [`Self::keyboard_owner`] names it, with the menu dropdown and tab bar
    /// popup as drawn earlier this frame.
    ///
    /// `at_frame_start` is `Covered` when something it yields to was open as
    /// the frame began, which keeps it hidden for the frame that closes that,
    /// so that it cannot take the same Escape; and during a tab drag.
    pub(super) fn yielding_overlay_cover(
        &self,
        win: &PerWindowState,
        overlay: WindowOverlay,
        at_frame_start: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) -> OverlayCover {
        if at_frame_start == OverlayCover::Covered {
            return OverlayCover::Covered;
        }
        // A drag reaches this through `at_frame_start`.
        let samples = KeyboardSamples {
            held: None,
            menu,
            tab_popup,
            drag: TabDrag {
                before_bar: TabBarDragState::Idle,
                drawn: TabBarDragState::Idle,
            },
        };
        if self.keyboard_owner(win, samples) == KeyboardOwner::Overlay(overlay) {
            OverlayCover::Clear
        } else {
            OverlayCover::Covered
        }
    }
}

/// The focused pane's surface that is ahead of its others, if it has one open
/// and is drawn.
fn focused_surface(win: &PerWindowState) -> Option<(PaneId, PaneSurface)> {
    let tab = win.tabs.active_tab();
    let focused = tab.active_pane;
    if tab.zoomed_pane.is_some_and(|zoomed| zoomed != focused) {
        return None;
    }
    let pane = tab.pane_tree.find(focused)?;
    PaneSurface::in_front(&pane.view_state).map(|surface| (focused, surface))
}

/// Whether a pane surface that a yielding overlay waits for is open: one of
/// the focused pane's. Another pane's search bar or history list does not
/// have the keyboard, and the overlay is drawn above it.
pub(super) fn pane_overlay_open(win: &PerWindowState) -> bool {
    focused_surface(win).is_some()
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
    use crate::gui::search::{SearchBarAction, show_search_bar};
    use crate::gui::tab_bar_bench::sample_tab_bar;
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
                // The editor is in the tab bar, which one tab alone hides.
                gui.config.tabs.show_single_tab = true;
                gui.apply_deferred_action(KeyAction::AddTabToNewGroup, win, WindowId::for_test(1));
                assert!(win.group_editor.is_some(), "a new group opens its editor");
            }
            WindowOverlay::SaveLayoutPrompt => gui.pending_save_layout = Some(String::new()),
            WindowOverlay::About => gui.about_window_open = true,
            WindowOverlay::Welcome => gui.welcome.open(),
            WindowOverlay::PresetPicker => win.preset_picker.open(),
            WindowOverlay::LayoutPicker => win.layout_picker.open(),
            WindowOverlay::CommandPalette => {
                win.command_palette.open(win.tabs.active_tab().active_pane);
            }
        }
    }

    fn presence(gui: &FreminalGui, win: &PerWindowState) -> OverlayPresence {
        OverlayPresence::sample(|overlay| gui.overlay_state(win, overlay))
    }

    #[test]
    fn the_command_palette_yields_to_every_other_overlay() {
        assert_eq!(
            WindowOverlay::ALL.last(),
            Some(&WindowOverlay::CommandPalette)
        );
    }

    #[test]
    fn the_layout_picker_yields_to_every_overlay_but_the_command_palette() {
        assert_eq!(
            WindowOverlay::ALL.iter().rev().nth(1),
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

    // The tab bar reports its popup open in the frame the group editor
    // closes, which only that report's history tells apart.
    #[test]
    fn a_popup_report_from_the_group_editor_that_has_closed_is_a_closing_overlay() {
        let (gui, win) = quiet_window();
        let owner = |held| {
            gui.keyboard_owner(
                &win,
                KeyboardSamples {
                    held,
                    menu: MenuDropdown::Closed,
                    tab_popup: TabBarPopup::Open,
                    drag: TabDrag {
                        before_bar: TabBarDragState::Idle,
                        drawn: TabBarDragState::Idle,
                    },
                },
            )
        };
        assert_eq!(
            owner(Some(WindowOverlay::TabGroupEditor)),
            KeyboardOwner::ClosingOverlay(WindowOverlay::TabGroupEditor)
        );
        for held in [
            None,
            Some(WindowOverlay::TabRenameEditor),
            Some(WindowOverlay::About),
        ] {
            assert_eq!(owner(held), KeyboardOwner::TabBarPopup, "{held:?}");
        }
    }

    // ── one frame, in the order `App::update` runs it ───────────────

    const SCREEN: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(800.0, 600.0),
    };
    /// Where the panes start, below the tab bar.
    const PANES_TOP: f32 = 200.0;

    /// A window, and where the divider between its two panes is.
    struct App {
        ctx: egui::Context,
        gui: FreminalGui,
        win: PerWindowState,
        divider: f32,
        /// A pane to give the focus once this frame has drawn, as hovering
        /// one does.
        focus_at_end: Option<PaneId>,
        /// Where the panes start.
        panes_top: f32,
        /// Where to draw a popup, as a combo box in a dialog opens one.
        popup: Option<Pos2>,
    }

    /// What one frame decided and painted.
    struct AppFrame {
        prompt: ConsentOutcome,
        owner: KeyboardOwner,
        lists: Vec<(PaneId, PaletteAction)>,
        bars: Vec<(PaneId, SearchBarAction)>,
        labels: Vec<(String, Pos2)>,
        /// How long egui asked to wait before the next frame.
        repaint_delay: std::time::Duration,
    }

    impl AppFrame {
        /// The history lists that did something.
        fn list_actions(&self) -> Vec<(PaneId, PaletteAction)> {
            let mut acted = self.lists.clone();
            acted.retain(|(_, action)| *action != PaletteAction::None);
            acted
        }

        /// The search bars that did something.
        fn bar_actions(&self) -> Vec<(PaneId, SearchBarAction)> {
            let mut acted = self.bars.clone();
            acted.retain(|(_, action)| *action != SearchBarAction::None);
            acted
        }

        fn label(&self, wanted: &str) -> Pos2 {
            self.labels
                .iter()
                .find(|(text, _)| text == wanted)
                .map_or_else(
                    || panic!("{wanted} is drawn: {:?}", self.labels),
                    |&(_, at)| at,
                )
        }
    }

    /// The panes of the active tab, in tree order.
    fn panes(win: &PerWindowState) -> Vec<PaneId> {
        win.tabs
            .active_tab()
            .pane_tree
            .iter_panes()
            .expect("the tab has panes")
            .iter()
            .map(|pane| pane.id)
            .collect()
    }

    fn view(win: &mut PerWindowState, pane: PaneId) -> &mut ViewState {
        &mut win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(pane)
            .expect("the pane is in the active tab")
            .view_state
    }

    /// Split the active pane, which keeps the focus.
    fn split(win: &mut PerWindowState) {
        let id = crate::gui::panes::PaneIdGenerator::new(100).next_id();
        let (pane, _rx) = crate::gui::test_support::pane_with_input_rx(
            id,
            freminal_terminal_emulator::snapshot::TerminalSnapshot::empty(),
        );
        let tab = win.tabs.active_tab_mut();
        let target = tab.active_pane;
        tab.pane_tree
            .split_with_id(target, crate::gui::panes::SplitDirection::Horizontal, pane)
            .expect("the split succeeds");
    }

    /// A window of `tabs` tabs whose active pane is not split.
    fn app(tabs: u64) -> App {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
        let _ = gui.welcome.dismiss();
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        for (tab, title) in win.tabs.iter_mut().zip(["tab-a", "tab-b", "tab-c"]) {
            let pane = tab.active_pane_mut().expect("the tab has an active pane");
            title.clone_into(&mut pane.title);
        }
        gui.discovered_layouts = vec![freminal_common::layout::LayoutSummary {
            name: "Dev".to_owned(),
            description: None,
            path: std::path::PathBuf::from("/nonexistent/Dev.toml"),
        }];
        App {
            ctx: egui::Context::default(),
            gui,
            win,
            divider: 400.0,
            focus_at_end: None,
            panes_top: PANES_TOP,
            popup: None,
        }
    }

    /// A window of one tab split in two. Returns it with the left pane, which
    /// has the focus, and the right one.
    fn split_app() -> (App, PaneId, PaneId) {
        let mut app = app(1);
        split(&mut app.win);
        let ids = panes(&app.win);
        assert_eq!(app.win.tabs.active_tab().active_pane, ids[0]);
        (app, ids[0], ids[1])
    }

    /// The toast stack, as `App::update` draws it after the panes.
    fn draw_toasts(ctx: &egui::Context, gui: &FreminalGui, win: &mut PerWindowState) {
        win.published.clear_chrome_toast_rects();
        let mut stack = gui.toasts.borrow_mut();
        if stack.is_empty() {
            return;
        }
        let resources = crate::gui::toast::ToastFrameResources {
            render_state: &win.toast_render_state,
            font_manager: win.terminal_widget.font_manager_mut(),
        };
        let outcome = stack.show(ctx, SCREEN, WindowId::for_test(1), |_| None, resources, 1.0);
        win.published.publish_chrome_toast_rects(outcome.rects);
    }

    const POPUP_SIZE: egui::Vec2 = egui::vec2(60.0, 20.0);

    fn popup_id() -> egui::Id {
        egui::Id::unique("test_popup")
    }

    fn draw_popup(ui: &egui::Ui, at: Pos2) {
        egui::Popup::new(popup_id(), ui.ctx().clone(), at, ui.layer_id())
            .open_memory(egui::SetOpenCommand::Bool(true))
            .show(|ui| {
                ui.allocate_exact_size(POPUP_SIZE, egui::Sense::click());
            });
    }

    /// Each drawn pane's search bar and history list, as `frame.owner` says.
    fn draw_panes(
        ui: &mut egui::Ui,
        win: &mut PerWindowState,
        (divider, panes_top): (f32, f32),
        frame: &mut AppFrame,
    ) {
        let seed = vec!["ls".to_owned()];
        let (recent, texts) = (VecDeque::new(), HashMap::new());
        let zoomed = win.tabs.active_tab().zoomed_pane;
        let area = SCREEN.with_min_y(panes_top);
        for (index, pane) in panes(win).into_iter().enumerate() {
            if zoomed.is_some_and(|zoomed| zoomed != pane) {
                continue;
            }
            let rect = match (zoomed, win.tabs.active_tab().pane_tree.pane_count()) {
                (None, Ok(2)) if index == 0 => area.with_max_x(divider),
                (None, Ok(2)) => area.with_min_x(divider),
                _ => area,
            };
            let state = view(win, pane);
            if state.search_state.is_open {
                let input = frame.owner.input_of(pane, PaneSurface::SearchBar);
                let action = show_search_bar(ui, state, rect, pane, input).action;
                if action == SearchBarAction::Close {
                    state.search_state.close();
                }
                frame.bars.push((pane, action));
            }
            if state.command_history.is_open {
                let action = show_command_history_palette(
                    ui,
                    &mut state.command_history,
                    rect,
                    pane,
                    frame.owner.input_of(pane, PaneSurface::CommandHistory),
                    HistorySources {
                        seed: Some(&seed),
                        recent: &recent,
                        texts: &texts,
                    },
                );
                if action != PaletteAction::None {
                    state.command_history.close();
                }
                frame.lists.push((pane, action));
            }
            focus_pressed_surface(ui.ctx(), win, pane);
        }
    }

    impl App {
        fn frame(&mut self, events: Vec<egui::Event>) -> AppFrame {
            self.frame_under(MenuDropdown::Closed, TabBarPopup::Closed, events)
        }

        fn frame_under(
            &mut self,
            menu: MenuDropdown,
            tab_popup: TabBarPopup,
            events: Vec<egui::Event>,
        ) -> AppFrame {
            let Self {
                ctx,
                gui,
                win,
                divider,
                focus_at_end,
                panes_top,
                popup: popup_at,
            } = self;
            let raw = egui::RawInput {
                screen_rect: Some(SCREEN),
                events,
                ..Default::default()
            };
            let status_look =
                crate::gui::program_status_watch::refresh_program_status(&mut win.tabs);
            let mut frame = AppFrame {
                prompt: ConsentOutcome::Idle,
                owner: KeyboardOwner::Menu,
                lists: Vec::new(),
                bars: Vec::new(),
                labels: Vec::new(),
                repaint_delay: std::time::Duration::ZERO,
            };
            let output = ctx.run_ui(raw, |ui| {
                let picker_cover = gui.picker_cover(win);
                let preset_cover = gui.preset_picker_cover(win);
                let palette_cover = gui.command_palette_cover(win);
                let held = gui.overlay_ahead_of_panes(win);
                let before_bar = TabDrag::before_bar(win);
                let sampled = sample_tab_bar(gui, win, &status_look);
                let bar = gui.show_tab_bar(win, ui, &status_look, sampled);
                let drag = TabDrag {
                    before_bar,
                    drawn: bar.drag,
                };
                let popup = if tab_popup == TabBarPopup::Open {
                    tab_popup
                } else {
                    bar.popup
                };
                let _ = gui.show_save_layout_prompt(ui.ctx(), win);
                let _ = gui.show_preset_picker(
                    ui.ctx(),
                    win,
                    preset_cover.with_drag(drag),
                    menu,
                    popup,
                );
                gui.show_layout_picker(ui.ctx(), win, picker_cover.with_drag(drag), menu, popup);
                gui.show_command_palette(ui.ctx(), win, palette_cover.with_drag(drag), menu, popup);
                frame.prompt = win.consent.show(ui.ctx());
                gui.show_about_window(ui.ctx());
                gui.show_welcome_overlay(ui.ctx());
                frame.owner = gui.keyboard_owner(
                    win,
                    KeyboardSamples {
                        held,
                        menu,
                        tab_popup: popup,
                        drag,
                    },
                );
                draw_panes(ui, win, (*divider, *panes_top), &mut frame);
                if let Some(at) = *popup_at {
                    draw_popup(ui, at);
                }
                if let Some(pane) = focus_at_end.take() {
                    win.tabs.active_tab_mut().active_pane = pane;
                }
                draw_toasts(ui.ctx(), gui, win);
                gui.raise_keyboard_owner(ui.ctx(), win, menu, popup, drag.drawn);
            });
            frame.labels = output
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
            frame.repaint_delay = output
                .viewport_output
                .values()
                .map(|viewport| viewport.repaint_delay)
                .min()
                .expect("the root viewport has output");
            output.drop_without_applying_deltas();
            frame
        }

        /// Frames enough for new areas to size themselves and take focus.
        fn settle(&mut self) -> AppFrame {
            self.frame(Vec::new());
            self.frame(Vec::new());
            self.frame(Vec::new())
        }

        fn action(&mut self, action: KeyAction) {
            self.gui
                .apply_deferred_action(action, &mut self.win, WindowId::for_test(1));
            self.settle();
        }

        fn click(&mut self, at: Pos2) -> AppFrame {
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.frame(vec![button(at, true)]);
            self.frame(vec![button(at, false)])
        }

        /// A tab picked up in the bar of a window of three tabs. Returns
        /// where the pointer is.
        fn drag_a_tab(&mut self) -> Pos2 {
            let press = self.settle().label("tab-b");
            let held = press + egui::vec2(12.0, 0.0);
            self.frame(vec![egui::Event::PointerMoved(press)]);
            self.frame(vec![button(press, true)]);
            self.frame(vec![egui::Event::PointerMoved(held)]);
            assert!(self.win.dragging_tab.is_some(), "setup: a tab is picked up");
            held
        }

        fn active(&self) -> PaneId {
            self.win.tabs.active_tab().active_pane
        }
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

    fn text(typed: &str) -> Vec<egui::Event> {
        vec![egui::Event::Text(typed.to_owned())]
    }

    /// The surfaces drawn in an egui area of their own, with a text field, which
    /// this harness draws. Hints mode reads its keys in the terminal widget, so
    /// it is tested where whole windows are drawn.
    const DRAWN_IN_AREAS: [PaneSurface; 2] = [PaneSurface::SearchBar, PaneSurface::CommandHistory];

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn inserted() -> PaletteAction {
        PaletteAction::Submit("ls".to_owned())
    }

    // ── who has the keyboard ────────────────────────────────────────

    /// The values [`KeyboardSamples::drag`] can take.
    const DRAGS: [TabDrag; 4] = {
        use TabBarDragState::{Dragging, Idle};
        [
            TabDrag {
                before_bar: Idle,
                drawn: Idle,
            },
            TabDrag {
                before_bar: Idle,
                drawn: Dragging,
            },
            TabDrag {
                before_bar: Dragging,
                drawn: Idle,
            },
            TabDrag {
                before_bar: Dragging,
                drawn: Dragging,
            },
        ]
    };

    /// Whether something that has the keyboard does.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Keys {
        Taken,
        Left,
    }

    /// Count everything that would act on a key under `samples`: the pane
    /// surfaces, the open overlays, the focused terminal, and whatever the
    /// samples say is open.
    fn takers(gui: &FreminalGui, win: &PerWindowState, samples: KeyboardSamples) -> Vec<String> {
        let tab = win.tabs.active_tab();
        let focused = tab.active_pane;
        let owner = gui.keyboard_owner(win, samples);
        let mut takers = Vec::new();
        let mut focused_has_a_surface = Keys::Left;
        for pane in tab.pane_tree.iter_panes().expect("the tab has panes") {
            for surface in PaneSurface::ALL {
                if surface.state(&pane.view_state) == OverlayState::Closed {
                    continue;
                }
                if pane.id == focused {
                    focused_has_a_surface = Keys::Taken;
                }
                let drawn = tab.zoomed_pane.is_none_or(|zoomed| zoomed == pane.id);
                if drawn && owner.input_of(pane.id, surface) == ListInput::Takes {
                    takers.push(format!("{surface:?} of {}", pane.id));
                }
            }
        }
        for overlay in WindowOverlay::ALL {
            if gui.overlay_state(win, overlay) == OverlayState::Closed {
                if samples.held == Some(overlay) {
                    takers.push(format!("the closing {overlay:?}"));
                }
                continue;
            }
            let acts = match overlay.pane_list_precedence() {
                // Drawn, and reading its keys, whenever it is open.
                PaneListPrecedence::Overlay => Keys::Taken,
                PaneListPrecedence::PaneList => {
                    let at_start = if samples.held.is_some() {
                        OverlayCover::Covered
                    } else {
                        gui.overlay_cover(win, overlay)
                    };
                    let cover = gui.yielding_overlay_cover(
                        win,
                        overlay,
                        at_start.with_drag(samples.drag),
                        samples.menu,
                        samples.tab_popup,
                    );
                    match cover {
                        OverlayCover::Clear => Keys::Taken,
                        OverlayCover::Covered => Keys::Left,
                    }
                }
            };
            if acts == Keys::Taken {
                takers.push(format!("{overlay:?}"));
            }
        }
        if samples.menu == MenuDropdown::Open {
            takers.push("the menu".to_owned());
        }
        if samples.tab_popup == TabBarPopup::Open {
            takers.push("the tab bar popup".to_owned());
        }
        if samples.drag != DRAGS[0] {
            takers.push("the tab drag".to_owned());
        }
        // The terminal widget's own rule, and the one frame it stays held
        // after something closes. Only a drawn pane's widget runs.
        let ending = matches!(
            owner,
            KeyboardOwner::ClosingOverlay(_) | KeyboardOwner::EndingTabDrag
        );
        if !owner.holds_every_terminal()
            && !gui.modal_open(win)
            && !ending
            && focused_has_a_surface == Keys::Left
            && tab.zoomed_pane.is_none_or(|zoomed| zoomed == focused)
        {
            takers.push("the terminal".to_owned());
        }
        takers
    }

    #[test]
    fn exactly_one_thing_has_the_keyboard() {
        let dialogs = WindowOverlay::ALL
            .into_iter()
            .filter(|overlay| overlay.pane_list_precedence() == PaneListPrecedence::Overlay);
        let held: Vec<_> = std::iter::once(None).chain(dialogs.map(Some)).collect();
        let opened = std::iter::once(None).chain(WindowOverlay::ALL.into_iter().map(Some));
        for overlay in opened {
            let (mut app, left, right) = split_app();
            if let Some(overlay) = overlay {
                open(&mut app.gui, &mut app.win, overlay);
                // Opening some overlays adds or moves tabs.
                assert_eq!(panes(&app.win), [left, right], "{overlay:?}");
            }
            let pairs: Vec<_> = [left, right]
                .into_iter()
                .flat_map(|pane| PaneSurface::ALL.map(|surface| (pane, surface)))
                .collect();
            for opened in 0..1_u32 << pairs.len() {
                for last in PaneSurface::ALL {
                    for (bit, &(pane, surface)) in pairs.iter().enumerate() {
                        let state = view(&mut app.win, pane);
                        state.last_opened_surface = last;
                        let open = opened & (1 << bit) != 0;
                        match surface {
                            PaneSurface::SearchBar => state.search_state.is_open = open,
                            PaneSurface::CommandHistory => state.command_history.is_open = open,
                            PaneSurface::Hints if open => state.hints.open(),
                            PaneSurface::Hints => state.hints.close(),
                        }
                    }
                    for (focused, other) in [(left, right), (right, left)] {
                        // A zoom on the other pane hides the focused one. No
                        // path leaves a tab like that, and the answer is still
                        // pinned here.
                        for zoomed in [None, Some(focused), Some(other)] {
                            let tab = app.win.tabs.active_tab_mut();
                            tab.active_pane = focused;
                            tab.zoomed_pane = zoomed;
                            assert_one_taker(&app, overlay, &held);
                        }
                    }
                }
            }
        }
    }

    /// Over every sample: exactly one taker, unless two things that belong to
    /// no pane are open at once, when no pane's surface and no filterable list
    /// may join them.
    ///
    /// With the focused pane hidden by another's zoom, no surface owns the
    /// keys, the focused pane's included. An open dialog, menu, popup, drag or
    /// filterable list takes them as usual. With none of those, the owner is
    /// the focused pane's terminal, which is not drawn, so nothing reads them.
    fn assert_one_taker(app: &App, open: Option<WindowOverlay>, held: &[Option<WindowOverlay>]) {
        for &held in held {
            for menu in [MenuDropdown::Closed, MenuDropdown::Open] {
                for tab_popup in [TabBarPopup::Closed, TabBarPopup::Open] {
                    for drag in DRAGS {
                        let samples = KeyboardSamples {
                            held,
                            menu,
                            tab_popup,
                            drag,
                        };
                        let takers = takers(&app.gui, &app.win, samples);
                        let dialog = open.filter(|overlay| {
                            overlay.pane_list_precedence() == PaneListPrecedence::Overlay
                        });
                        let dialogs = match (dialog, held) {
                            (Some(a), Some(b)) if a != b => 2,
                            (None, None) => 0,
                            _ => 1,
                        };
                        let outside_panes = dialogs
                            + usize::from(menu == MenuDropdown::Open)
                            + usize::from(tab_popup == TabBarPopup::Open)
                            + usize::from(drag != DRAGS[0]);
                        let tab = app.win.tabs.active_tab();
                        let context = || {
                            format!(
                                "{takers:?}: {open:?} {samples:?} focused {} zoomed {:?} {:?}",
                                tab.active_pane,
                                tab.zoomed_pane,
                                tab.pane_tree
                                    .iter_panes()
                                    .expect("panes")
                                    .iter()
                                    .map(|pane| (
                                        pane.id,
                                        PaneSurface::ALL
                                            .map(|surface| surface.state(&pane.view_state)),
                                        pane.view_state.last_opened_surface,
                                    ))
                                    .collect::<Vec<_>>()
                            )
                        };
                        let hidden = tab
                            .zoomed_pane
                            .is_some_and(|zoomed| zoomed != tab.active_pane);
                        let owner = app.gui.keyboard_owner(&app.win, samples);
                        if hidden {
                            assert!(!matches!(owner, KeyboardOwner::Pane(..)), "{}", context());
                        }
                        if hidden && outside_panes == 0 && open.is_none() {
                            assert_eq!(takers, Vec::<String>::new(), "{}", context());
                            assert_eq!(
                                owner,
                                KeyboardOwner::Terminal(tab.active_pane),
                                "{}",
                                context()
                            );
                        } else if outside_panes <= 1 {
                            assert_eq!(takers.len(), 1, "{}", context());
                        } else {
                            assert!(
                                !takers.iter().any(|taker| taker.contains(" of ")
                                    || taker.contains("Picker")
                                    || taker == "the terminal"),
                                "{}",
                                context()
                            );
                        }
                    }
                }
            }
        }
    }

    // ── the history list under a window overlay ─────────────────────

    /// A window with the history list open and settled.
    fn list_app(tabs: u64) -> (App, PaneId) {
        let mut app = app(tabs);
        let pane = app.active();
        PaneSurface::CommandHistory.open(view(&mut app.win, pane));
        app.settle();
        (app, pane)
    }

    #[test]
    fn a_list_with_nothing_over_it_takes_the_keyboard() {
        let (mut app, pane) = list_app(1);
        let got = app.frame(key(egui::Key::Enter));
        assert_eq!(got.list_actions(), [(pane, inserted())]);
    }

    #[test]
    fn the_enter_that_answers_a_prompt_reaches_neither_surface() {
        for surface in DRAWN_IN_AREAS {
            let mut app = app(1);
            let pane = app.active();
            surface.open(view(&mut app.win, pane));
            app.settle();
            // Broadcast is the prompt a plain Enter confirms.
            app.win
                .consent
                .open_broadcast(crate::gui::consent::BroadcastPrompt {
                    tab_id: app.win.tabs.active_tab().id,
                    pane_count: 2,
                });
            app.settle();

            let got = app.frame(key(egui::Key::Enter));

            assert!(matches!(got.prompt, ConsentOutcome::Confirmed(_)));
            assert_eq!(got.list_actions(), [], "{surface:?}");
            assert_eq!(got.bar_actions(), [], "{surface:?}");
        }
    }

    #[test]
    fn the_escape_that_cancels_a_prompt_closes_neither_surface() {
        for surface in DRAWN_IN_AREAS {
            let mut app = app(1);
            let pane = app.active();
            surface.open(view(&mut app.win, pane));
            app.settle();
            open(&mut app.gui, &mut app.win, WindowOverlay::ConsentPrompt);
            app.settle();

            let got = app.frame(key(egui::Key::Escape));

            assert!(matches!(got.prompt, ConsentOutcome::Cancelled(_)));
            let state = view(&mut app.win, pane);
            assert_eq!(surface.state(state), OverlayState::Open, "{surface:?}");
        }
    }

    #[test]
    fn a_menu_or_the_tab_bar_popup_leaves_the_list_inert() {
        for (menu, tab_popup) in [
            (MenuDropdown::Open, TabBarPopup::Closed),
            (MenuDropdown::Closed, TabBarPopup::Open),
        ] {
            let (mut app, _pane) = list_app(1);
            for pressed in [egui::Key::Enter, egui::Key::Escape] {
                let got = app.frame_under(menu, tab_popup, key(pressed));
                assert_eq!(got.list_actions(), [], "{menu:?} {tab_popup:?}");
            }
        }
    }

    #[test]
    fn a_dialog_leaves_the_list_inert_and_the_hidden_lists_do_not() {
        for overlay in WindowOverlay::ALL {
            let (mut app, pane) = list_app(1);
            open(&mut app.gui, &mut app.win, overlay);
            app.settle();
            // Plain text: every dialog is offered it, and none answers to it.
            app.frame(text("l"));
            let query = view(&mut app.win, pane).command_history.list.query.clone();
            // The pickers yield to the list, so they are not drawn while it is
            // open and it must keep the keyboard.
            let expected = match overlay.pane_list_precedence() {
                PaneListPrecedence::Overlay => "",
                PaneListPrecedence::PaneList => "l",
            };
            assert_eq!(query, expected, "{overlay:?}");
        }
    }

    // ── a tab drag ──────────────────────────────────────────────────

    #[test]
    fn the_escape_that_cancels_a_drag_closes_neither_surface() {
        for surface in DRAWN_IN_AREAS {
            let mut app = app(3);
            let pane = app.active();
            surface.open(view(&mut app.win, pane));
            let held = app.drag_a_tab();
            let is_open = |app: &mut App| surface.state(view(&mut app.win, pane));

            app.frame(key(egui::Key::Escape));
            assert_eq!(app.win.dragging_tab, None, "the drag is cancelled");
            assert_eq!(is_open(&mut app), OverlayState::Open, "{surface:?}");
            // The press the drag held is still down.
            app.frame(key(egui::Key::Escape));
            assert_eq!(is_open(&mut app), OverlayState::Open, "{surface:?}");

            app.frame(vec![button(held, false)]);
            app.settle();
            app.frame(key(egui::Key::Escape));
            assert_eq!(is_open(&mut app), OverlayState::Closed, "{surface:?}");
        }
    }

    #[test]
    fn an_escape_in_the_frame_of_the_release_leaves_the_list_open() {
        let (mut app, _pane) = list_app(3);
        let held = app.drag_a_tab();
        let mut events = vec![button(held, false)];
        events.extend(key(egui::Key::Escape));
        assert_eq!(app.frame(events).list_actions(), []);
    }

    #[test]
    fn enter_during_a_drag_inserts_nothing() {
        let (mut app, _pane) = list_app(3);
        app.drag_a_tab();
        assert_eq!(app.frame(key(egui::Key::Enter)).list_actions(), []);
    }

    /// A window of three tabs with `picker` open and a tab picked up.
    fn dragging_under(picker: WindowOverlay) -> (App, Pos2) {
        let mut app = app(3);
        open(&mut app.gui, &mut app.win, picker);
        let held = app.drag_a_tab();
        (app, held)
    }

    #[test]
    fn a_tab_drag_leaves_an_open_picker_inert() {
        // The command palette closes instead, which its own tests cover.
        let pickers = WindowOverlay::ALL.into_iter().filter(|overlay| {
            overlay.pane_list_precedence() == PaneListPrecedence::PaneList
                && *overlay != WindowOverlay::CommandPalette
        });
        for picker in pickers {
            for pressed in [egui::Key::Escape, egui::Key::Enter] {
                let (mut app, _held) = dragging_under(picker);
                app.frame(key(pressed));
                let state = app.gui.overlay_state(&app.win, picker);
                assert_eq!(state, OverlayState::Open, "{picker:?} {pressed:?}");
            }
            let (mut app, held) = dragging_under(picker);
            let mut events = vec![button(held, false)];
            events.extend(key(egui::Key::Escape));
            app.frame(events);
            let state = app.gui.overlay_state(&app.win, picker);
            assert_eq!(state, OverlayState::Open, "{picker:?} on release");
        }
    }

    // ── two panes ───────────────────────────────────────────────────

    /// The history list open in the left pane, the focus in the right one, and
    /// the layout picker open.
    fn picker_beside_a_list(zoomed: Option<()>) -> (App, PaneId, PaneId) {
        let (mut app, left, right) = split_app();
        PaneSurface::CommandHistory.open(view(&mut app.win, left));
        app.settle();
        let tab = app.win.tabs.active_tab_mut();
        tab.active_pane = right;
        tab.zoomed_pane = zoomed.map(|()| right);
        app.win.layout_picker.open();
        app.settle();
        (app, left, right)
    }

    #[test]
    fn a_list_in_an_unfocused_or_hidden_pane_leaves_the_picker_the_keyboard() {
        for zoomed in [None, Some(())] {
            let (mut app, left, _right) = picker_beside_a_list(zoomed);
            app.frame(text("de"));
            let query = view(&mut app.win, left).command_history.list.query.clone();
            assert_eq!(query, "", "{zoomed:?}");

            let got = app.frame(key(egui::Key::Enter));

            assert_eq!(got.list_actions(), [], "{zoomed:?}");
            assert!(!app.win.layout_picker.is_open(), "{zoomed:?}: it chose");
        }
    }

    #[test]
    fn a_click_goes_to_the_list_or_the_picker_under_it_and_not_to_both() {
        let (mut app, left, _right) = picker_beside_a_list(None);
        let row = app.settle().label("ls");
        let got = app.click(row);
        assert_eq!(got.list_actions(), [(left, inserted())]);
        assert!(app.win.layout_picker.is_open());

        // Enough layouts that the picker reaches below the list, which is
        // drawn over its upper part.
        let (mut app, left, _right) = picker_beside_a_list(None);
        let template = app.gui.discovered_layouts[0].clone();
        app.gui.discovered_layouts = (0..7)
            .map(|i| {
                let mut layout = template.clone();
                layout.name = format!("layout-{i}");
                // A row is identified by its file.
                layout.path = format!("/nonexistent/layout-{i}.toml").into();
                layout
            })
            .collect();
        let row = app.settle().label("layout-6");
        let list = app.ctx.memory(|memory| {
            memory
                .area_rect(PaneSurface::CommandHistory.area_id(left))
                .expect("the list is drawn")
        });
        assert!(row.y > list.bottom(), "setup: {row:?} is below {list:?}");
        let got = app.click(row);
        assert_eq!(got.list_actions(), []);
        assert!(!app.win.layout_picker.is_open(), "the row was chosen");
    }

    /// What takes the keyboard from the left pane's surface between frames.
    #[derive(Debug, Clone, Copy)]
    enum TakenBy {
        /// The right pane's surface, opened and focused.
        OtherPanesSurface(PaneSurface),
        /// The right pane's terminal.
        OtherPanesTerminal,
        /// A consent prompt that arrives.
        Prompt,
    }

    #[test]
    fn a_field_takes_no_text_in_the_frame_it_loses_the_keyboard() {
        let takers = [
            TakenBy::OtherPanesSurface(PaneSurface::SearchBar),
            TakenBy::OtherPanesSurface(PaneSurface::CommandHistory),
            TakenBy::OtherPanesTerminal,
            TakenBy::Prompt,
        ];
        for loser in DRAWN_IN_AREAS {
            for taker in takers {
                // The left pane is drawn first, so nothing has taken the
                // focus from its field when it draws.
                let (mut app, left, right) = split_app();
                loser.open(view(&mut app.win, left));
                app.settle();
                app.frame(text("a"));
                assert_eq!(query(&mut app, left, loser), "a", "setup: {loser:?}");
                match taker {
                    TakenBy::OtherPanesSurface(surface) => {
                        surface.open(view(&mut app.win, right));
                        app.win.tabs.active_tab_mut().active_pane = right;
                    }
                    TakenBy::OtherPanesTerminal => {
                        app.win.tabs.active_tab_mut().active_pane = right;
                    }
                    TakenBy::Prompt => broadcast(&mut app),
                }

                app.frame(text("b"));

                assert_eq!(query(&mut app, left, loser), "a", "{loser:?} {taker:?}");
            }
        }
    }

    /// The press reaches the field after it has read the frame's text, and the
    /// focus it asks for is given up again. A menu is open, so the click leaves
    /// the surface without the keyboard.
    #[test]
    fn a_click_on_a_field_without_the_keyboard_lets_no_text_into_it() {
        for surface in DRAWN_IN_AREAS {
            let (mut app, left, _right) = split_app();
            surface.open(view(&mut app.win, left));
            let at = app.settle().label(hint(surface));
            for events in [
                vec![egui::Event::PointerMoved(at)],
                [vec![button(at, true)], text("x")].concat(),
                [vec![button(at, false)], text("y")].concat(),
                text("z"),
            ] {
                app.frame_under(MenuDropdown::Open, TabBarPopup::Closed, events);
                assert_eq!(query(&mut app, left, surface), "", "{surface:?}");
            }
        }
    }

    // ── a press on an unfocused pane's surface ──────────────────────

    fn active(app: &App) -> PaneId {
        app.win.tabs.active_tab().active_pane
    }

    /// `surface` open in the unfocused one of two panes: the left one, or with
    /// `Side::Right`, a right one too narrow to hold it.
    #[derive(Debug, Clone, Copy)]
    enum Side {
        Left,
        Right,
    }

    /// Returns the app, the surface's pane and the focused one.
    fn unfocused(surface: PaneSurface, side: Side) -> (App, PaneId, PaneId) {
        let (mut app, left, right) = split_app();
        let (with, focused) = match side {
            Side::Left => (left, right),
            Side::Right => {
                app.divider = 640.0;
                (right, left)
            }
        };
        surface.open(view(&mut app.win, with));
        app.settle();
        focus(&mut app, focused);
        (app, with, focused)
    }

    fn hint(surface: PaneSurface) -> &'static str {
        match surface {
            PaneSurface::SearchBar => "Search\u{2026}",
            PaneSurface::CommandHistory => "Filter\u{2026}",
            PaneSurface::Hints => unreachable!("hints mode has no field"),
        }
    }

    /// What the decision says for each pane in the frame `events` make.
    fn pressed_in(app: &mut App, events: Vec<egui::Event>) -> [Option<PaneSurface>; 2] {
        app.frame(events);
        let ids = panes(&app.win);
        [ids[0], ids[1]].map(|pane| pressed_surface(&app.ctx, pane))
    }

    #[test]
    fn a_press_is_on_the_surface_under_it() {
        for surface in DRAWN_IN_AREAS {
            let (mut app, pane, _) = unfocused(surface, Side::Left);
            let at = app.settle().label(hint(surface));
            let hover = vec![egui::Event::PointerMoved(at)];
            assert_eq!(pressed_in(&mut app, hover), [None, None], "a hover");
            let press = vec![button(at, true)];
            assert_eq!(pressed_in(&mut app, press), [Some(surface), None]);
            let held = vec![egui::Event::PointerMoved(at)];
            assert_eq!(pressed_in(&mut app, held), [None, None], "held");
            app.frame(vec![button(at, false)]);

            let beside = Pos2::new(10.0, SCREEN.max.y - 10.0);
            assert!(!surface_rect(&app, surface, pane).contains(beside));
            app.frame(vec![egui::Event::PointerMoved(beside)]);
            let press = vec![button(beside, true)];
            assert_eq!(pressed_in(&mut app, press), [None, None], "on no surface");
        }
    }

    #[test]
    fn a_press_on_a_picker_over_a_surface_is_not_on_the_surface() {
        for surface in DRAWN_IN_AREAS {
            let (mut app, left, right) = picker_over(surface);
            let at = surface_rect(&app, surface, left)
                .intersect(area_rect(&app, picker_id()))
                .center();
            app.frame(vec![egui::Event::PointerMoved(at)]);
            let press = vec![button(at, true)];
            assert_eq!(pressed_in(&mut app, press), [None, None], "{surface:?}");
            assert_eq!(active(&app), right, "{surface:?}");
        }
    }

    #[test]
    fn a_click_on_an_unfocused_surface_gives_it_the_keyboard() {
        for surface in DRAWN_IN_AREAS {
            for side in [Side::Left, Side::Right] {
                let (mut app, pane, neighbour) = unfocused(surface, side);
                let field = app.settle().label(hint(surface));
                let at = match side {
                    Side::Left => field,
                    // The part hanging over the neighbour.
                    Side::Right => {
                        let edge = surface_rect(&app, surface, pane).left() + 20.0;
                        assert!(edge < app.divider, "setup: {edge}");
                        Pos2::new(edge, field.y)
                    }
                };
                app.frame(vec![egui::Event::PointerMoved(at)]);
                assert_eq!(
                    pointer_reach(&app.ctx, Some(at), neighbour),
                    PointerReach::Covered
                );
                app.frame(vec![button(at, true)]);
                assert_eq!(active(&app), pane, "{surface:?} {side:?}");
                app.frame(vec![button(at, false)]);
                app.settle();

                app.frame(text("q"));

                assert_eq!(query(&mut app, pane, surface), "q", "{surface:?} {side:?}");
                assert_eq!(active(&app), pane, "{surface:?} {side:?}");
            }
        }
    }

    /// Text typed at once: in the first frame the surface has the keyboard.
    #[test]
    fn text_in_the_frame_after_the_press_reaches_the_clicked_field() {
        for surface in DRAWN_IN_AREAS {
            let (mut app, pane, _) = unfocused(surface, Side::Left);
            let at = app.settle().label(hint(surface));
            app.frame(vec![egui::Event::PointerMoved(at)]);
            app.frame(vec![button(at, true), button(at, false)]);

            app.frame(text("q"));

            assert_eq!(query(&mut app, pane, surface), "q", "{surface:?}");
        }
    }

    #[test]
    fn the_click_that_focuses_the_pane_still_does_what_it_did() {
        // A history row.
        let (mut app, pane, _) = unfocused(PaneSurface::CommandHistory, Side::Left);
        let row = app.settle().label("ls");
        let got = app.click(row);
        assert_eq!(got.list_actions(), [(pane, inserted())]);
        assert_eq!(active(&app), pane);

        // A button.
        let (mut app, pane, _) = unfocused(PaneSurface::SearchBar, Side::Left);
        let next = crate::gui::icons::ChromeIcon::ChevronRight.glyph();
        let next = app.settle().label(&next);
        let got = app.click(next);
        assert_eq!(got.bar_actions(), [(pane, SearchBarAction::Next)]);
        assert_eq!(active(&app), pane);

        // The close button, whose cross is a text in Retro only.
        let (mut app, pane, _) = unfocused(PaneSurface::SearchBar, Side::Left);
        crate::gui::chrome_style::apply_chrome(
            &app.ctx,
            &freminal_common::gui_theme::StyleProfile::Retro.defaults(),
            &freminal_common::themes::CATPPUCCIN_MOCHA,
            1.0,
        );
        let close = crate::gui::icons::ChromeIcon::Close.glyph();
        let close = app.settle().label(&close);
        let got = app.click(close);
        assert_eq!(got.bar_actions(), [(pane, SearchBarAction::Close)]);
        assert_eq!(active(&app), pane);

        // The caret in the field: the text goes in where the click was.
        let (mut app, left, right) = split_app();
        PaneSurface::SearchBar.open(view(&mut app.win, left));
        app.settle();
        app.frame(text("abcdef"));
        focus(&mut app, right);
        let typed = app.settle().label("abcdef");
        // Just inside the text's left end.
        let start = Pos2::new(typed.x - 19.0, typed.y);
        app.click(start);
        app.settle();
        app.frame(text("0"));
        assert_eq!(query(&mut app, left, PaneSurface::SearchBar), "0abcdef");
    }

    #[test]
    fn a_click_on_the_surface_behind_puts_it_in_front() {
        use PaneSurface::{CommandHistory, SearchBar};
        for (behind, in_front) in [(SearchBar, CommandHistory), (CommandHistory, SearchBar)] {
            let (mut app, left, right) = split_app();
            behind.open(view(&mut app.win, left));
            in_front.open(view(&mut app.win, left));
            app.settle();
            focus(&mut app, right);
            let at = app.settle().label(hint(behind));

            app.click(at);
            app.settle();
            app.frame(text("q"));

            assert_eq!(active(&app), left, "{behind:?}");
            assert_eq!(query(&mut app, left, behind), "q", "{behind:?}");
            assert_eq!(query(&mut app, left, in_front), "", "{behind:?}");
        }
    }

    #[test]
    fn escape_closes_only_the_focused_panes_search_bar() {
        let (mut app, left, right) = split_app();
        PaneSurface::SearchBar.open(view(&mut app.win, left));
        PaneSurface::SearchBar.open(view(&mut app.win, right));
        app.settle();

        let got = app.frame(key(egui::Key::Escape));

        assert_eq!(got.bar_actions(), [(left, SearchBarAction::Close)]);
        assert!(view(&mut app.win, right).search_state.is_open);
    }

    #[test]
    fn typing_in_one_pane_reaches_no_other_panes_search_bar() {
        let (mut app, left, right) = split_app();
        PaneSurface::SearchBar.open(view(&mut app.win, left));
        app.settle();
        app.win.tabs.active_tab_mut().active_pane = right;
        app.settle();

        app.frame(text("x"));

        assert_eq!(view(&mut app.win, left).search_state.query, "");
    }

    /// One pane with `first` opened and then `second`, by their actions.
    fn both_open(first: PaneSurface, second: PaneSurface) -> (App, PaneId) {
        let mut app = app(1);
        let pane = app.active();
        for surface in [first, second] {
            app.action(match surface {
                PaneSurface::SearchBar => KeyAction::OpenSearch,
                PaneSurface::CommandHistory => KeyAction::ShowCommandHistory,
                PaneSurface::Hints => KeyAction::EnterHintsMode,
            });
        }
        (app, pane)
    }

    fn query(app: &mut App, pane: PaneId, surface: PaneSurface) -> String {
        let state = view(&mut app.win, pane);
        match surface {
            PaneSurface::SearchBar => state.search_state.query.clone(),
            PaneSurface::CommandHistory => state.command_history.list.query.clone(),
            PaneSurface::Hints => unreachable!("hints mode has no query"),
        }
    }

    #[test]
    fn the_surface_opened_last_has_the_keyboard() {
        use PaneSurface::{CommandHistory, SearchBar};
        for (first, last) in [(CommandHistory, SearchBar), (SearchBar, CommandHistory)] {
            let (mut app, pane) = both_open(first, last);

            app.frame(text("l"));
            assert_eq!(query(&mut app, pane, last), "l", "{last:?} opened last");
            assert_eq!(query(&mut app, pane, first), "", "{last:?} opened last");

            let got = app.frame(key(egui::Key::Enter));
            let (lists, bars) = match last {
                SearchBar => (vec![], vec![(pane, SearchBarAction::Next)]),
                CommandHistory => (vec![(pane, inserted())], vec![]),
                PaneSurface::Hints => unreachable!("not one of the two above"),
            };
            assert_eq!(got.list_actions(), lists, "{last:?}");
            assert_eq!(got.bar_actions(), bars, "{last:?}");

            // Inserting a command closes the list; Escape closes the bar.
            if last == SearchBar {
                app.frame(key(egui::Key::Escape));
            }
            assert_eq!(last.state(view(&mut app.win, pane)), OverlayState::Closed);
            assert_eq!(first.state(view(&mut app.win, pane)), OverlayState::Open);
            // The other has the keyboard from the next frame.
            app.settle();
            app.frame(text("s"));
            assert_eq!(query(&mut app, pane, first), "s", "{first:?} takes over");
        }
    }

    #[test]
    fn escape_closes_only_the_surface_opened_last() {
        use PaneSurface::{CommandHistory, SearchBar};
        for (first, last) in [(CommandHistory, SearchBar), (SearchBar, CommandHistory)] {
            let (mut app, pane) = both_open(first, last);
            app.frame(key(egui::Key::Escape));
            let state = view(&mut app.win, pane);
            assert_eq!(last.state(state), OverlayState::Closed, "{last:?}");
            assert_eq!(first.state(state), OverlayState::Open, "{last:?}");
        }
    }

    #[test]
    fn opening_an_open_surface_again_brings_it_forward() {
        use PaneSurface::{CommandHistory, SearchBar};
        for (first, last) in [(CommandHistory, SearchBar), (SearchBar, CommandHistory)] {
            let (mut app, pane) = both_open(first, last);
            app.action(match first {
                SearchBar => KeyAction::OpenSearch,
                CommandHistory => KeyAction::ShowCommandHistory,
                PaneSurface::Hints => unreachable!("not one of the two above"),
            });
            app.frame(text("l"));
            assert_eq!(query(&mut app, pane, first), "l", "{first:?} again");
            assert_eq!(query(&mut app, pane, last), "", "{first:?} again");
        }
    }

    // ── the pointer over something that hangs over a pane ───────────

    #[test]
    fn a_list_hanging_over_the_next_pane_takes_the_pointer_from_it() {
        let (mut app, left, right) = split_app();
        app.divider = 200.0;
        PaneSurface::CommandHistory.open(view(&mut app.win, left));
        let row = app.settle().label("ls");
        let list = app.ctx.memory(|memory| {
            memory
                .area_rect(PaneSurface::CommandHistory.area_id(left))
                .expect("the list is drawn")
        });
        assert!(list.right() > 250.0, "setup: it hangs over: {list:?}");
        let over_right = Some(Pos2::new(250.0, row.y));

        assert_eq!(
            pointer_reach(&app.ctx, over_right, right),
            PointerReach::Covered
        );
        // Its own pane is still reached through it.
        assert_eq!(
            pointer_reach(&app.ctx, Some(row), left),
            PointerReach::Reaches
        );
        let clear = Some(Pos2::new(700.0, 580.0));
        assert_eq!(pointer_reach(&app.ctx, clear, right), PointerReach::Reaches);
    }

    #[test]
    fn a_search_bar_hanging_over_the_next_pane_takes_the_pointer_from_it() {
        let (mut app, left, right) = split_app();
        app.divider = 600.0;
        PaneSurface::SearchBar.open(view(&mut app.win, right));
        app.settle();
        let bar = app.ctx.memory(|memory| {
            memory
                .area_rect(PaneSurface::SearchBar.area_id(right))
                .expect("the bar is drawn")
        });
        assert!(bar.left() < 590.0, "setup: it hangs over: {bar:?}");
        let over_left = Some(Pos2::new(590.0, bar.center().y));

        assert_eq!(
            pointer_reach(&app.ctx, over_left, left),
            PointerReach::Covered
        );
        assert_eq!(
            pointer_reach(&app.ctx, over_left, right),
            PointerReach::Reaches
        );
    }

    #[test]
    fn a_dialog_takes_the_pointer_from_every_pane() {
        let (mut app, left, right) = split_app();
        app.win.layout_picker.open();
        let over = Some(app.settle().label("Dev"));
        for pane in [left, right] {
            assert_eq!(pointer_reach(&app.ctx, over, pane), PointerReach::Covered);
        }
    }

    // ── what has the keyboard is on top ─────────────────────────────

    fn area_rect(app: &App, id: egui::Id) -> Rect {
        app.ctx
            .memory(|memory| memory.area_rect(id))
            .expect("the area has been drawn")
    }

    fn surface_rect(app: &App, surface: PaneSurface, pane: PaneId) -> Rect {
        area_rect(app, surface.area_id(pane))
    }

    fn picker_id() -> egui::Id {
        egui::Id::unique(Some("Load Layout"))
    }

    /// The identity of what the pointer at `at` would reach.
    fn top_at(app: &App, at: Pos2) -> Option<egui::Id> {
        app.ctx.layer_id_at(at).map(|layer| layer.id)
    }

    fn focus(app: &mut App, pane: PaneId) {
        app.win.tabs.active_tab_mut().active_pane = pane;
        app.settle();
    }

    /// `surface` open in the unfocused left pane, then the layout picker.
    fn picker_over(surface: PaneSurface) -> (App, PaneId, PaneId) {
        let (mut app, left, right) = split_app();
        surface.open(view(&mut app.win, left));
        app.settle();
        focus(&mut app, right);
        app.win.layout_picker.open();
        app.settle();
        (app, left, right)
    }

    #[test]
    fn a_picker_is_drawn_above_another_panes_surfaces() {
        for surface in DRAWN_IN_AREAS {
            let (app, left, _right) = picker_over(surface);
            let both = surface_rect(&app, surface, left).intersect(area_rect(&app, picker_id()));
            assert!(
                both.is_positive(),
                "setup: they overlap {surface:?} {both:?}"
            );
            assert_eq!(
                top_at(&app, both.center()),
                Some(picker_id()),
                "{surface:?}"
            );
        }
    }

    #[test]
    fn an_unfocused_search_bar_leaves_the_picker_the_keyboard() {
        let (mut app, left, _right) = picker_over(PaneSurface::SearchBar);
        app.frame(text("de"));
        assert_eq!(view(&mut app.win, left).search_state.query, "");

        let got = app.frame(key(egui::Key::Enter));

        assert_eq!(got.bar_actions(), []);
        assert!(!app.win.layout_picker.is_open(), "the picker chose");
    }

    /// Two panes with a surface each, overlapping, the left pane focused.
    /// Returns a point both cover.
    fn overlapping(on_left: PaneSurface, on_right: PaneSurface) -> (App, PaneId, PaneId, Pos2) {
        for divider in [200.0, 600.0, 700.0] {
            let (mut app, left, right) = split_app();
            app.divider = divider;
            focus(&mut app, right);
            on_right.open(view(&mut app.win, right));
            app.settle();
            focus(&mut app, left);
            on_left.open(view(&mut app.win, left));
            app.settle();
            let both =
                surface_rect(&app, on_left, left).intersect(surface_rect(&app, on_right, right));
            if both.is_positive() {
                return (app, left, right, both.center());
            }
        }
        panic!("{on_left:?} and {on_right:?} never overlap");
    }

    #[test]
    fn the_focused_panes_surface_is_drawn_above_the_others() {
        for on_left in DRAWN_IN_AREAS {
            for on_right in DRAWN_IN_AREAS {
                let (mut app, left, right, at) = overlapping(on_left, on_right);
                for (focused, surface) in [(left, on_left), (right, on_right), (left, on_left)] {
                    focus(&mut app, focused);
                    assert_eq!(
                        top_at(&app, at),
                        Some(surface.area_id(focused)),
                        "{on_left:?} left, {on_right:?} right, {focused} focused"
                    );
                }
            }
        }
    }

    /// Both panes' history lists, and where the right one's row is, which the
    /// left one hangs over.
    fn two_lists() -> (App, PaneId, PaneId, Pos2) {
        use PaneSurface::CommandHistory;
        let (mut app, left, right, _) = overlapping(CommandHistory, CommandHistory);
        let both = surface_rect(&app, CommandHistory, left).intersect(surface_rect(
            &app,
            CommandHistory,
            right,
        ));
        let row = app
            .settle()
            .labels
            .iter()
            .find(|(text, at)| text == "ls" && both.contains(*at))
            .map(|&(_, at)| at)
            .expect("a row in the overlap");
        (app, left, right, row)
    }

    #[test]
    fn a_click_on_an_overlap_goes_to_the_owner_only() {
        let (mut app, left, right, row) = two_lists();
        assert_eq!(app.click(row).list_actions(), [(left, inserted())]);
        assert_eq!(
            PaneSurface::CommandHistory.state(view(&mut app.win, right)),
            OverlayState::Open
        );

        let (mut app, _left, right, row) = two_lists();
        focus(&mut app, right);
        assert_eq!(app.click(row).list_actions(), [(right, inserted())]);
    }

    #[test]
    fn a_click_in_the_frame_after_the_keyboard_changes_hands_goes_to_the_new_owner() {
        let (mut app, _left, right, row) = two_lists();
        app.frame(vec![egui::Event::PointerMoved(row)]);
        app.focus_at_end = Some(right);
        app.frame(Vec::new());

        let got = app.frame(vec![button(row, true), button(row, false)]);

        assert_eq!(got.list_actions(), [(right, inserted())]);
    }

    #[test]
    fn raising_the_owner_asks_for_no_frame() {
        let (mut app, _left, _right, _row) = two_lists();
        // Past egui's fade-in, which asks for frames of its own.
        app.settle();
        app.settle();
        app.settle();
        let got = app.frame(Vec::new());
        assert!(
            got.repaint_delay > std::time::Duration::ZERO,
            "{:?}",
            got.repaint_delay
        );
    }

    #[test]
    fn nothing_is_raised_over_a_right_click_menu() {
        let (mut app, _left, right, row) = two_lists();
        let before = top_at(&app, row);
        view(&mut app.win, right).context_menu_pos = Some(row);
        focus(&mut app, right);
        assert_eq!(top_at(&app, row), before);
    }

    // ── the dialogs, which do not ask who has the keyboard ──────────

    #[test]
    fn what_the_dialogs_do_with_a_key_agrees_with_the_owner() {
        let dialogs: Vec<_> = WindowOverlay::ALL
            .into_iter()
            .filter(|overlay| overlay.pane_list_precedence() == PaneListPrecedence::Overlay)
            .collect();
        let mut disagreements = Vec::new();
        let mut acted_cases = 0;
        for (index, &first) in dialogs.iter().enumerate() {
            // `first` alone, then with each dialog after it.
            for second in std::iter::once(None).chain(dialogs.iter().skip(index + 1).map(Some)) {
                for pressed in [egui::Key::Escape, egui::Key::Enter] {
                    let mut app = app(1);
                    let opened: Vec<_> = std::iter::once(first).chain(second.copied()).collect();
                    for &overlay in &opened {
                        open(&mut app.gui, &mut app.win, overlay);
                    }
                    let before = app.settle();
                    let got = app.frame(key(pressed));
                    let owner = before.owner;
                    for &overlay in &opened {
                        let acted = app.gui.overlay_state(&app.win, overlay)
                            == OverlayState::Closed
                            || (overlay == WindowOverlay::ConsentPrompt
                                && got.prompt != ConsentOutcome::Idle);
                        if acted {
                            acted_cases += 1;
                            if owner != KeyboardOwner::Overlay(overlay) {
                                disagreements.push((pressed, owner, overlay));
                            }
                        }
                    }
                }
            }
        }
        // Alone or in pairs, only the owner acts on a key.
        assert_eq!(disagreements, []);
        assert_eq!(acted_cases, 17, "how many cases had a dialog act");
    }

    // ── dialogs over a pane's surfaces ──────────────────────────────

    /// The egui area `overlay` is drawn in, if it has one of its own.
    fn overlay_area(win: &PerWindowState, overlay: WindowOverlay) -> Option<egui::Id> {
        let window = |title: &str| egui::Id::unique(Some(title));
        match overlay {
            // What `open` asks: to close a pane.
            WindowOverlay::ConsentPrompt => Some(window("Close \u{2014} Running Commands")),
            // A text field inside the tab bar.
            WindowOverlay::TabRenameEditor => None,
            WindowOverlay::TabGroupEditor => win
                .group_editor
                .as_ref()
                .map(|editor| egui::Id::unique(("group_editor", editor.group))),
            WindowOverlay::SaveLayoutPrompt => Some(window("Save Layout")),
            WindowOverlay::About => Some(window("About Freminal")),
            WindowOverlay::Welcome => Some(window("Welcome to Freminal")),
            WindowOverlay::PresetPicker => Some(window("New Tab with Preset")),
            WindowOverlay::LayoutPicker => Some(window("Load Layout")),
            WindowOverlay::CommandPalette => Some(window("Command Palette")),
        }
    }

    /// Which pane has a surface open, relative to the focus.
    #[derive(Debug, Clone, Copy)]
    enum Where {
        Focused,
        Other,
    }

    /// `surface` open in the left pane, then `overlay`, placed so that they
    /// overlap. Returns the app, the left pane, the overlay's area and a
    /// point both cover.
    fn dialog_over(
        overlay: WindowOverlay,
        surface: PaneSurface,
        place: Where,
    ) -> Option<(App, PaneId, egui::Id, Pos2)> {
        for panes_top in [200.0, 40.0, 260.0] {
            for divider in [400.0, 600.0, 200.0] {
                let (mut app, left, right) = split_app();
                (app.panes_top, app.divider) = (panes_top, divider);
                surface.open(view(&mut app.win, left));
                app.settle();
                if matches!(place, Where::Other) {
                    focus(&mut app, right);
                }
                open(&mut app.gui, &mut app.win, overlay);
                app.settle();
                app.settle();
                let area = overlay_area(&app.win, overlay)?;
                let drawn = app.ctx.memory(|memory| memory.area_rect(area))?;
                let both = drawn.intersect(surface_rect(&app, surface, left));
                if both.is_positive() {
                    return Some((app, left, area, both.center()));
                }
            }
        }
        panic!("{overlay:?} never overlaps {surface:?}");
    }

    #[test]
    fn every_dialog_is_drawn_above_a_panes_surfaces_and_takes_their_clicks() {
        for overlay in WindowOverlay::ALL {
            for surface in DRAWN_IN_AREAS {
                for place in [Where::Focused, Where::Other] {
                    // A filterable list is hidden while the focused pane has a
                    // surface open, and the rename editor is in the tab bar.
                    let hidden = matches!(
                        (overlay.pane_list_precedence(), place),
                        (PaneListPrecedence::PaneList, Where::Focused)
                    ) || overlay == WindowOverlay::TabRenameEditor;
                    if hidden {
                        continue;
                    }
                    let what = format!("{overlay:?} over {surface:?}, {place:?}");
                    let (mut app, _left, area, at) =
                        dialog_over(overlay, surface, place).expect("it has an area");
                    assert_eq!(top_at(&app, at), Some(area), "{what}");
                    app.frame(vec![egui::Event::PointerMoved(at)]);
                    for pressed in [true, false] {
                        let got = app.frame(vec![button(at, pressed)]);
                        assert_eq!(got.list_actions(), [], "{what}");
                        assert_eq!(got.bar_actions(), [], "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn of_two_dialogs_the_owner_is_on_top() {
        let mut compared = 0;
        let dialogs: Vec<_> = WindowOverlay::ALL
            .into_iter()
            .filter(|overlay| overlay.pane_list_precedence() == PaneListPrecedence::Overlay)
            .collect();
        for (index, &first) in dialogs.iter().enumerate() {
            for &second in dialogs.iter().skip(index + 1) {
                let mut app = app(1);
                // The owner first, so that the other is the newer window.
                open(&mut app.gui, &mut app.win, first);
                app.settle();
                open(&mut app.gui, &mut app.win, second);
                app.settle();
                app.settle();
                let (Some(owner), Some(other)) = (
                    overlay_area(&app.win, first),
                    overlay_area(&app.win, second),
                ) else {
                    continue;
                };
                let both = area_rect(&app, owner).intersect(area_rect(&app, other));
                if both.is_positive() {
                    assert_eq!(
                        top_at(&app, both.center()),
                        Some(owner),
                        "{first:?} {second:?}"
                    );
                    compared += 1;
                }
            }
        }
        // The four centred windows overlap each other. The group editor hangs
        // under the tab bar and reaches only one of them.
        assert_eq!(compared, 7);
    }

    fn broadcast(app: &mut App) {
        let prompt = crate::gui::consent::BroadcastPrompt {
            tab_id: app.win.tabs.active_tab().id,
            pane_count: 2,
        };
        app.win.consent.open_broadcast(prompt);
    }

    /// Press Enter in every frame from the prompt's arrival. When one answers
    /// it, the frame before must have painted it on top of the list.
    fn assert_answered_only_on_top(app: &mut App, pane: PaneId, arriving: Vec<egui::Event>) {
        const TITLE: &str = "Enable Broadcast Input";
        let area = egui::Id::unique(Some(TITLE));
        let list = surface_rect(app, PaneSurface::CommandHistory, pane);
        broadcast(app);
        let mut events = arriving;
        let mut seen_on_top = false;
        for frame in 0..8 {
            events.extend(key(egui::Key::Enter));
            let got = app.frame(std::mem::take(&mut events));
            if got.prompt != ConsentOutcome::Idle {
                assert!(seen_on_top, "frame {frame} answered a prompt not on top");
                return;
            }
            let drawn = area_rect(app, area);
            let both = drawn.intersect(list);
            assert!(both.is_positive(), "setup: {drawn:?} {list:?}");
            seen_on_top = got.labels.iter().any(|(text, _)| text == TITLE)
                && top_at(app, both.center()) == Some(area);
        }
        panic!("the prompt was never answered");
    }

    #[test]
    fn a_prompt_arriving_over_a_list_is_answered_only_once_it_is_on_top() {
        let (mut app, pane) = list_app(1);
        assert_answered_only_on_top(&mut app, pane, Vec::new());
    }

    /// Its window has been shown before, so egui still has its place in the
    /// order, below the list, and the list is pressed as it arrives.
    #[test]
    fn a_prompt_arriving_while_the_list_is_pressed_is_answered_only_once_on_top() {
        let mut app = app(1);
        let pane = app.active();
        broadcast(&mut app);
        app.settle();
        app.frame(key(egui::Key::Escape));
        app.settle();
        PaneSurface::CommandHistory.open(view(&mut app.win, pane));
        app.settle();
        // Above the dialog's place, on the list's title.
        let title = app.settle().label("Command history");
        app.frame(vec![egui::Event::PointerMoved(title)]);
        assert_answered_only_on_top(&mut app, pane, vec![button(title, true)]);
    }

    #[test]
    fn a_force_close_waits_for_the_prompt_to_be_on_top() {
        let (mut app, pane) = list_app(1);
        app.win
            .consent
            .open_close(crate::gui::consent::ClosePrompt {
                scope: crate::gui::close_guard::CloseScope::Pane(pane),
                running: Vec::new(),
            });
        app.frame(Vec::new());
        assert!(app.win.consent.take_shown_close().is_none(), "one frame in");
        app.frame(Vec::new());
        assert!(app.win.consent.take_shown_close().is_some());
    }

    #[test]
    fn a_popup_opened_over_a_dialog_stays_above_it() {
        let mut app = app(1);
        app.win
            .consent
            .open_close(crate::gui::consent::ClosePrompt {
                scope: crate::gui::close_guard::CloseScope::Pane(app.active()),
                running: Vec::new(),
            });
        app.settle();
        let area = overlay_area(&app.win, WindowOverlay::ConsentPrompt).expect("an area");
        let at = area_rect(&app, area).center();
        app.popup = Some(at);
        app.settle();
        app.settle();
        let inside = at + egui::vec2(20.0, 15.0);
        assert_eq!(top_at(&app, inside), Some(popup_id()));
    }

    // ── toasts ──────────────────────────────────────────────────────

    /// Show a toast that has already arrived in the middle of the window.
    fn toast(app: &mut App) -> Rect {
        app.gui.toasts.borrow_mut().push_arrived(
            "toasted",
            crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
        );
        app.settle();
        app.win.published.chrome_toast_rects()[0]
    }

    fn toasts(app: &App) -> usize {
        app.gui.toasts.borrow().len()
    }

    /// Which of the toast and what it overlaps came first. egui puts whatever
    /// appears on top, so only one already covered shows that the toast is
    /// held above.
    #[derive(Debug, Clone, Copy)]
    enum Arrives {
        ToastLast,
        ToastFirst,
    }

    const ARRIVALS: [Arrives; 2] = [Arrives::ToastLast, Arrives::ToastFirst];

    /// Run `open` and push a toast, in the order `arrives` says.
    fn open_with_toast(app: &mut App, arrives: Arrives, open: impl FnOnce(&mut App)) -> Rect {
        match arrives {
            Arrives::ToastLast => {
                open(app);
                app.settle();
                toast(app)
            }
            Arrives::ToastFirst => {
                let rect = toast(app);
                open(app);
                app.settle();
                app.settle();
                rect
            }
        }
    }

    /// A picker with rows above, under and below where a toast appears.
    fn long_picker(arrives: Arrives) -> (App, Rect) {
        let mut app = app(1);
        let template = app.gui.discovered_layouts[0].clone();
        app.gui.discovered_layouts = (0..9)
            .map(|i| {
                let mut layout = template.clone();
                layout.name = format!("layout-{i}");
                layout.path = format!("/nonexistent/layout-{i}.toml").into();
                layout
            })
            .collect();
        let rect = open_with_toast(&mut app, arrives, |app| app.win.layout_picker.open());
        (app, rect)
    }

    #[test]
    fn a_toast_over_a_picker_takes_the_click() {
        for arrives in ARRIVALS {
            let (mut app, rect) = long_picker(arrives);
            let rows = app.settle().labels;
            let under = rows
                .iter()
                .find(|(text, at)| text.starts_with("layout-") && rect.y_range().contains(at.y))
                .map(|(_, at)| Pos2::new(rect.center().x, at.y))
                .expect("a row under the toast");

            app.click(under);

            assert_eq!(toasts(&app), 0, "the toast was clicked");
            assert!(app.win.layout_picker.is_open());
            assert!(app.gui.pending_load_layout.is_none());
        }
    }

    #[test]
    fn next_to_a_toast_the_owner_still_gets_the_click() {
        for arrives in ARRIVALS {
            let (mut app, rect) = long_picker(arrives);
            let clear = app
                .settle()
                .labels
                .iter()
                .find(|(text, at)| text.starts_with("layout-") && !rect.y_range().contains(at.y))
                .map(|&(_, at)| at)
                .expect("a row clear of the toast");

            app.click(clear);

            assert!(!app.win.layout_picker.is_open(), "the row was chosen");
            assert!(app.gui.toasts.borrow().holds("toasted"));
        }
    }

    #[test]
    fn a_toast_over_a_history_list_takes_the_click() {
        for arrives in ARRIVALS {
            let mut app = app(1);
            let pane = app.active();
            app.panes_top = 260.0;
            let rect = open_with_toast(&mut app, arrives, |app| {
                PaneSurface::CommandHistory.open(view(&mut app.win, pane));
            });
            let both = rect.intersect(surface_rect(&app, PaneSurface::CommandHistory, pane));
            assert!(both.is_positive(), "setup: {rect:?}");

            app.frame(vec![egui::Event::PointerMoved(both.center())]);
            for pressed in [true, false] {
                let got = app.frame(vec![button(both.center(), pressed)]);
                assert_eq!(got.list_actions(), []);
            }

            assert_eq!(toasts(&app), 0, "the toast was clicked");
            app.settle();
            // With no toast shown the list is what is there again.
            assert_eq!(
                top_at(&app, both.center()),
                Some(PaneSurface::CommandHistory.area_id(pane))
            );
        }
    }

    #[test]
    fn a_toast_over_a_dialog_takes_the_click() {
        for arrives in ARRIVALS {
            let mut app = app(1);
            let rect = open_with_toast(&mut app, arrives, |app| {
                app.gui.about_window_open = true;
            });
            let area = overlay_area(&app.win, WindowOverlay::About).expect("an area");
            let both = rect.intersect(area_rect(&app, area));
            assert!(both.is_positive(), "setup: {rect:?}");
            assert_ne!(top_at(&app, both.center()), Some(area));

            app.click(both.center());

            assert_eq!(toasts(&app), 0, "the toast was clicked");
            assert!(app.gui.about_window_open);
        }
    }
}
