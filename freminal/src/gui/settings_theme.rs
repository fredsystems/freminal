// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The Theme tab of the Settings window: the light or dark mode, and the theme
//! used in each.
//!
//! The themes offered, here and in the Presets tab, are the custom ones of the
//! draft followed by the built-in ones. Below the lists is the editor of the
//! custom ones.

use std::time::{Duration, Instant};

use egui::accesskit::Action;
use egui::{Event, FocusDirection, Id, Key, Response, Ui};
use freminal_common::config::ThemeMode;
use freminal_common::custom_theme::CustomThemesConfig;
use freminal_common::themes::{self, SharedTheme, ThemePalette};

use super::chrome_paint::row::{RowLabel, RowState, TabStop, item_row_with_stop};
use super::chrome_paint::surface::ChromeShape;
use super::hover_cursor::HoverAffordance;
use super::settings_scroll::{SCROLL_HINT, keep_in_view, scroll_by_keys};
use super::theme_editor::{ThemeDraft, ThemeEditor};
use super::theme_editor_panel;
use super::visual_preview::DebouncedPreview;

/// How long what is pointed at has to stay the same before it is previewed.
const POINTING_SETTLE: Duration = Duration::from_millis(200);

/// How long after what is previewed last changed a pointed theme may start to
/// be previewed, or take the place of another.
///
/// A preview repaints whole terminals, and the two lists alternate dark and
/// light themes. A preview may end at once, whatever ends it, but each one that
/// starts or replaces another comes this long after the last change of any
/// kind. A window of one second therefore holds at most two of those, and one
/// end more than that: five changes, or fewer than three flashes (pairs of
/// opposite changes). A theme the user newly chooses, or edits, is shown at once
/// and is not limited.
const POINTING_COOLDOWN: Duration = Duration::from_millis(500);

/// Whether the theme may be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeAccess {
    /// A mode and themes can be chosen.
    Editable,
    /// The config is managed or read-only: the caller has disabled the tab.
    ReadOnly,
    /// A prompt is asking about the unsaved changes: the lists are [`Listening::Held`].
    BehindPrompt,
}

/// One theme that can be chosen.
#[derive(Debug, Clone)]
pub(super) struct ThemeChoice {
    /// The theme. Its slug is what a config calls it by.
    pub(super) theme: SharedTheme,
    /// What it is called on screen.
    pub(super) label: String,
}

/// The themes that can be chosen: the custom ones by name, then the built-in
/// ones. A built-in theme whose slug a custom one has cannot be named in a
/// config, so it is left out.
pub(super) fn theme_choices(custom: &CustomThemesConfig) -> Vec<ThemeChoice> {
    let built_in = themes::all_themes()
        .iter()
        .filter(|theme| custom.get(&theme.slug).is_none())
        .map(|&theme| ThemeChoice {
            theme: theme.into(),
            label: theme.name.to_string(),
        });
    custom
        .names()
        .filter_map(|name| {
            custom.resolve(name).map(|theme| ThemeChoice {
                theme,
                label: theme_label(name, custom),
            })
        })
        .chain(built_in)
        .collect()
}

/// What the theme a config calls `name` is called on screen. A name that is no
/// theme is shown as it is.
pub(super) fn theme_label(name: &str, custom: &CustomThemesConfig) -> String {
    if custom.get(name).is_none() {
        themes::by_slug(name).map_or_else(|| name.to_owned(), |theme| theme.name.to_string())
    } else if themes::by_slug(name).is_some() {
        format!("{name} (custom, replaces the built-in)")
    } else {
        format!("{name} (custom)")
    }
}

/// Which of the two theme lists is being drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeList {
    Dark,
    Light,
}

impl ThemeList {
    const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark Theme:",
            Self::Light => "Light Theme:",
        }
    }

    /// What a row of this list is called by assistive technology. Every theme
    /// is in both lists, so the visible name alone would be said twice.
    fn row_name(self, theme: &str) -> String {
        match self {
            Self::Dark => format!("{theme}, dark theme"),
            Self::Light => format!("{theme}, light theme"),
        }
    }

    /// Keeps the rows of one list apart from the same names in the other.
    const fn id_salt(self) -> &'static str {
        match self {
            Self::Dark => "theme_dark_name",
            Self::Light => "theme_light_name",
        }
    }
}

/// Which device the preview follows: the one used last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Follows {
    /// Nothing is previewed as pointed at until one of the two is used.
    #[default]
    Neither,
    Pointer,
    Keyboard,
}

/// Whether a device was used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Use {
    #[default]
    Idle,
    Used,
}

impl Use {
    const fn or(self, other: Self) -> Self {
        match self {
            Self::Used => Self::Used,
            Self::Idle => other,
        }
    }
}

/// What the pointer did in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct InputUse {
    /// Moved, pressed, released or scrolled: the user pointing.
    pointer: Use,
    /// Any event of the pointer, including its leaving, and its arriving, which
    /// is not a movement. What a resting pointer does not send.
    pointer_events: Use,
}

impl InputUse {
    /// Read before the lists take their keys out of the input.
    fn of(ui: &Ui) -> Self {
        ui.input(|input| {
            let used = |used| if used { Use::Used } else { Use::Idle };
            let pointer = input.pointer.delta() != egui::Vec2::ZERO
                || input.pointer.any_pressed()
                || input.pointer.any_released()
                || input.smooth_scroll_delta() != egui::Vec2::ZERO;
            let pointer_events = input
                .events
                .iter()
                .any(|event| matches!(event, Event::PointerMoved(_) | Event::PointerGone));
            Self {
                pointer: used(pointer),
                pointer_events: used(pointer || pointer_events),
            }
        })
    }
}

/// What the user chose in this frame. A new choice is shown at once, and ends
/// any wait for what is pointed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chosen<'a> {
    Nothing,
    Mode,
    /// A theme its list did not have chosen.
    Theme(&'a str),
    /// The theme its list already had chosen. It changes nothing, so it is
    /// previewed no sooner than by pointing: a held key repeats it.
    Again(&'a str),
}

/// When what is previewed last changed, on egui's clock.
///
/// The clock is that of one Settings window, which counts from when it was
/// opened, so no time is carried from one window to the next. A new session
/// starts [`Self::Unstamped`]: whatever last changed did so before the first
/// frame, so counting that frame as the change waits at least long enough.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LastChange {
    /// Outside a frame, or since the last one was drawn.
    #[default]
    Unstamped,
    At(Duration),
}

/// What the Theme tab is pointed at, by the pointer or the keyboard. That theme
/// is previewed once it settles, and is never part of the draft.
///
/// Only the user's own pointing starts a preview. One that ends for any other
/// reason (what was previewed was applied, reloaded, chosen over, renamed or
/// deleted, or the rows moved under a resting pointer) stays ended until the
/// pointer moves or a list is used with keys again, so that no held or
/// repeating key can switch it off and on.
#[derive(Debug)]
pub(super) struct ThemePointing {
    follows: Follows,
    /// The row that had the keyboard focus on the last frame.
    focused_row: Option<Id>,
    /// What was pointed at on the last frame.
    aimed: Option<String>,
    /// What was used in the last two frames, the later one first. A focus
    /// moved backwards arrives one frame after the input, and a row scrolled
    /// under the pointer two.
    last_inputs: [InputUse; 2],
    /// The pointed theme that is previewed, and the one waiting to be.
    preview: DebouncedPreview<Option<String>>,
    /// Where the seconds of egui's clock are counted from.
    epoch: Instant,
    /// When the previewed theme last changed.
    changed: LastChange,
}

impl Default for ThemePointing {
    fn default() -> Self {
        Self {
            follows: Follows::default(),
            focused_row: None,
            aimed: None,
            last_inputs: Default::default(),
            preview: DebouncedPreview::new(None),
            epoch: Instant::now(),
            changed: LastChange::default(),
        }
    }
}

impl ThemePointing {
    /// Preview the theme `name` as pointing at it would, without the frames.
    #[cfg(test)]
    pub(super) fn point_at(&mut self, name: &str) {
        self.preview.apply_immediately(Some(name.to_owned()));
    }

    /// What a config would call the pointed theme to preview.
    pub(super) fn theme(&self) -> Option<&str> {
        self.preview.applied().as_deref()
    }

    /// Stop previewing, until the user points again. For when what is
    /// previewed was replaced.
    pub(super) fn withdraw(&mut self) {
        self.follows = Follows::Neither;
        self.aimed = None;
        self.show_theme(None, LastChange::Unstamped);
    }

    /// The Theme tab is no longer drawn. What was previewed last changed is
    /// kept: it limits the next preview.
    pub(super) fn leave(&mut self, seconds: f64) {
        self.withdraw();
        self.stamp(on_eguis_clock(seconds));
        self.focused_row = None;
        self.last_inputs = Default::default();
    }

    /// Whether a theme pointed at is still to be previewed.
    #[cfg(test)]
    pub(super) const fn is_waiting(&self) -> bool {
        self.preview.is_pending()
    }

    /// Preview `theme` at once.
    fn show_theme(&mut self, theme: Option<String>, when: LastChange) {
        if *self.preview.applied() != theme {
            self.changed = when;
        }
        self.preview.apply_immediately(theme);
    }

    /// Give a change made outside a frame the time of the first frame after.
    fn stamp(&mut self, now: Duration) {
        if self.changed == LastChange::Unstamped {
            self.changed = LastChange::At(now);
        }
    }

    /// `moved` is whether a move in a list was asked for in this frame,
    /// `input` what the pointer did, and `custom` the themes the lists were
    /// drawn from.
    fn update(
        &mut self,
        ui: &Ui,
        lists: [&ListUse<'_, ThemeChoice>; 2],
        chosen: Chosen<'_>,
        moved: Use,
        input: InputUse,
        custom: &CustomThemesConfig,
    ) {
        let now = on_eguis_clock(ui.input(|input| input.time));
        self.stamp(now);
        let [one_before, two_before] = self.last_inputs;
        self.last_inputs = [input, one_before];
        let pointer_events_lately = input
            .pointer_events
            .or(one_before.pointer_events)
            .or(two_before.pointer_events);
        let focused = lists.iter().find_map(|list| list.focused);
        let hovered = lists.iter().find_map(|list| list.hovered);
        let focused_row = focused.map(|(id, _)| id);
        if focused_row != self.focused_row {
            self.focused_row = focused_row;
            // A focus that moved by itself points at nothing. Anything else
            // that moves it is the user's own, and where that was a click the
            // hover below says so.
            let by_user = lists.iter().all(|list| list.focus_move == FocusMove::None);
            if by_user && focused_row.is_some() {
                self.follows = Follows::Keyboard;
            } else if by_user || self.follows == Follows::Keyboard {
                self.follows = Follows::Neither;
            }
        }
        // A move in a list is the keyboard's, though at an end of the list the
        // focus stays where it was. A pointer used in the same frame wins, as
        // it does over a move that changes the focus.
        if moved == Use::Used {
            self.follows = Follows::Keyboard;
        }
        if hovered.is_some() && input.pointer == Use::Used {
            self.follows = Follows::Pointer;
        }
        if lists.iter().any(|list| list.keyed.is_some()) {
            self.follows = Follows::Keyboard;
        }
        let focused = focused.map(|(_, choice)| &*choice.theme.slug);
        let target = match self.follows {
            Follows::Neither => None,
            Follows::Pointer => hovered.map(|choice| &*choice.theme.slug).or(focused),
            Follows::Keyboard => focused,
        };

        let moved_by_itself = self.follows == Follows::Pointer
            && pointer_events_lately == Use::Idle
            && target != self.aimed.as_deref();
        let gone = self
            .theme()
            .is_some_and(|name| custom.resolve(name).is_none());
        let chosen_over = match chosen {
            Chosen::Nothing => false,
            Chosen::Mode => true,
            Chosen::Theme(slug) | Chosen::Again(slug) => target != Some(slug),
        };
        if moved_by_itself || gone || chosen_over {
            self.withdraw();
            self.stamp(now);
            return;
        }
        self.aimed = target.map(str::to_owned);
        if matches!(chosen, Chosen::Theme(_)) {
            // The draft holds the choice, which is also what is pointed at.
            self.show_theme(self.aimed.clone(), LastChange::At(now));
            return;
        }
        self.preview_aimed(ui, now);
    }

    /// Preview what is pointed at, once it has settled and the last change is
    /// long enough ago.
    fn preview_aimed(&mut self, ui: &Ui, now: Duration) {
        let target = self.aimed.clone();
        if target == *self.preview.applied() {
            self.preview.apply_immediately(target);
            return;
        }
        // Ending a preview does not wait for the cooldown.
        let cooling = match self.changed {
            LastChange::At(changed) if target.is_some() => changed
                .saturating_add(POINTING_COOLDOWN)
                .saturating_sub(now),
            LastChange::At(_) | LastChange::Unstamped => Duration::ZERO,
        };
        // No wait is long enough while cooling: the time the theme was first
        // pointed at is kept, and nothing is applied.
        let settle = if cooling.is_zero() {
            POINTING_SETTLE
        } else {
            Duration::MAX
        };
        let instant = self.epoch + now;
        if self.preview.note(target, instant, settle).is_some() {
            self.changed = LastChange::At(now);
        } else if let Some(wait) = self.preview.due_in(instant, POINTING_SETTLE) {
            ui.ctx().request_repaint_after(wait.max(cooling));
        }
    }
}

/// The time egui gives in seconds.
fn on_eguis_clock(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// Draw the tab.
pub(super) fn show(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    pointing: &mut ThemePointing,
    shape: ChromeShape,
    access: ThemeAccess,
) {
    let theme = &mut *draft.theme;
    let custom = &*draft.custom_themes;
    let input = InputUse::of(ui);
    let listening = match access {
        ThemeAccess::BehindPrompt => Listening::Held,
        ThemeAccess::Editable | ThemeAccess::ReadOnly => Listening::Choosing,
    };
    if access == ThemeAccess::ReadOnly {
        ui.label(SCROLL_HINT);
        scroll_by_keys(ui);
    }

    let mode = theme.mode;
    show_mode_selector(ui, &mut theme.mode);
    let mut chosen = if theme.mode == mode {
        Chosen::Nothing
    } else {
        Chosen::Mode
    };
    ui.add_space(8.0);

    // A row's id is known once it is drawn, so the last frame's are kept.
    // The keys of a frame are acted on once, for the two theme lists and the
    // editor's two together.
    let [edit_salt, color_salt] = theme_editor_panel::LIST_SALTS;
    let memories = [
        ThemeList::Dark.id_salt(),
        ThemeList::Light.id_salt(),
        edit_salt,
        color_salt,
    ]
    .map(|salt| ui.scope_id().with(("one_stop_list", salt)));
    let ids: [Vec<DrawnRow>; 4] =
        memories.map(|memory| ui.data(|data| data.get_temp(memory)).unwrap_or_default());
    let keys = keys_in_lists(ui, [&ids[0], &ids[1], &ids[2], &ids[3]], listening);
    let row_id = |list: usize, at: usize| ids[list].get(at).map(|drawn| drawn.row);
    let [dark_keys, light_keys, edit_keys, color_keys] = [0, 1, 2, 3].map(|list| ListInput {
        memory: memories[list],
        focus: keys
            .focus
            .and_then(|(at, row)| (at == list).then(|| row_id(list, row)).flatten()),
        chose: keys.chose[list].and_then(|row| row_id(list, row)),
        listening,
    });

    let choices = theme_choices(custom);
    // Not `dark_name`: the deprecated `name` key wins over its default.
    let dark = custom.resolve(theme.effective_dark_name());
    let sample = dark.as_deref().filter(|_| theme.mode != ThemeMode::Light);
    let dark_list = show_list(
        ui,
        shape,
        ThemeList::Dark,
        dark_keys,
        &choices,
        dark.as_deref(),
        sample,
    );
    if let Some(picked) = dark_list.picked() {
        let picked = &picked.theme;
        // Choosing the theme in use changes nothing, however it is named.
        if dark.as_ref().is_none_or(|dark| dark.slug != picked.slug) {
            chosen = Chosen::Theme(&picked.slug);
            str::clone_into(&picked.slug, &mut theme.dark_name);
            // Left set, `name` would override a choice of the default theme.
            theme.name = None;
        } else {
            chosen = Chosen::Again(&picked.slug);
        }
    }
    ui.add_space(8.0);

    let light = custom.resolve(&theme.light_name);
    let sample = light.as_deref().filter(|_| theme.mode == ThemeMode::Light);
    let light_list = show_list(
        ui,
        shape,
        ThemeList::Light,
        light_keys,
        &choices,
        light.as_deref(),
        sample,
    );
    if let Some(picked) = light_list.picked() {
        let picked = &picked.theme;
        if light.as_ref().is_none_or(|light| light.slug != picked.slug) {
            chosen = Chosen::Theme(&picked.slug);
            str::clone_into(&picked.slug, &mut theme.light_name);
        } else {
            chosen = Chosen::Again(&picked.slug);
        }
    }

    // Read-only rows are disabled, so none is hovered or focused.
    // What is in the editor is not in these lists, so it points at nothing.
    pointing.update(
        ui,
        [&dark_list, &light_list],
        chosen,
        keys.moved,
        input,
        draft.custom_themes,
    );

    if access != ThemeAccess::ReadOnly {
        theme_editor_panel::show(ui, draft, editor, shape, [edit_keys, color_keys]);
    }
}

fn show_mode_selector(ui: &mut Ui, mode: &mut ThemeMode) {
    ui.label("Theme Mode:");
    ui.horizontal(|ui| {
        for (value, name) in [
            (ThemeMode::Dark, "Dark"),
            (ThemeMode::Light, "Light"),
            (ThemeMode::Auto, "Auto (follow OS)"),
        ] {
            keep_in_view(ui.selectable_value(mode, value, name)).clickable();
        }
    });
    ui.add_space(4.0);
    if *mode == ThemeMode::Auto {
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "Auto mode uses the dark theme when the OS is in dark mode,\nand the light theme when the OS is in light mode.",
        );
    }
}

/// One list of every theme under its label, with the colour `sample` between
/// them.
fn show_list<'a>(
    ui: &mut Ui,
    shape: ChromeShape,
    list: ThemeList,
    input: ListInput,
    choices: &'a [ThemeChoice],
    chosen: Option<&ThemePalette>,
    sample: Option<&ThemePalette>,
) -> ListUse<'a, ThemeChoice> {
    ui.label(list.label());
    ui.add_space(4.0);
    if let Some(theme) = sample {
        show_theme_preview(ui, theme);
        ui.add_space(4.0);
    }
    let chosen_at = chosen.and_then(|chosen| {
        choices
            .iter()
            .position(|choice| choice.theme.slug == chosen.slug)
    });
    let rows: Vec<Id> = choices
        .iter()
        .map(|choice| Id::unique((list.id_salt(), &*choice.theme.slug)))
        .collect();
    let chosen_row = chosen_at.unwrap_or(0);
    one_stop_list(
        ui,
        choices,
        &rows,
        chosen_row,
        input,
        |ui, at, choice, stop| {
            let state = if chosen_at == Some(at) {
                RowState::Selected
            } else {
                RowState::Idle
            };
            let label = RowLabel::named(&*choice.label, list.row_name(&choice.label));
            item_row_with_stop(ui, shape, state, stop, label, |_| {})
        },
    )
}

/// What one frame of a list was used for.
pub(super) struct ListUse<'a, T> {
    /// The item whose row was clicked, by the pointer or by a key left to
    /// egui.
    clicked: Option<&'a T>,
    /// The item whose row had the focus at an Enter or Space handled here.
    keyed: Option<&'a T>,
    /// The row that has the keyboard focus, and its item.
    focused: Option<(Id, &'a T)>,
    /// The item whose row the pointer is over.
    hovered: Option<&'a T>,
    focus_move: FocusMove,
}

/// Whether the list itself moved the focus in this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusMove {
    None,
    /// The focused item is gone, so the chosen one was given the focus.
    FromGone,
}

impl<'a, T> ListUse<'a, T> {
    /// The item chosen in this frame.
    pub(super) fn picked(&self) -> Option<&'a T> {
        self.clicked.or(self.keyed)
    }
}

/// Whether the lists act on keys and clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listening {
    Choosing,
    /// A prompt is asking: the focus stays where it is and nothing is chosen.
    Held,
}

/// Where a row was drawn last.
#[derive(Debug, Clone, Copy)]
struct DrawnRow {
    /// The identity of the item's row, which goes where the item goes.
    row: Id,
    /// The widget in it that takes the focus.
    response: Id,
}

/// What the keys of the frame left for one list.
#[derive(Debug, Clone, Copy)]
pub(super) struct ListInput {
    /// Where the rows drawn are kept for the next frame.
    memory: Id,
    /// The row of this list that has the focus.
    focus: Option<Id>,
    /// The row an Enter or Space chose.
    chose: Option<Id>,
    listening: Listening,
}

impl ListInput {
    /// Whether a row of this list has the focus, or had it until now.
    pub(super) const fn has_focus(self) -> bool {
        self.focus.is_some()
    }
}

/// Draw a list that Tab enters and leaves in one press each way.
///
/// Tab reaches the row that has the focus, or else the one at `chosen`. The
/// keys themselves are acted on by [`keys_in_lists`].
/// `rows` identifies the row of each item, so that the focus stays with its
/// item when the list changes; if the item is gone, it goes to `chosen`.
/// `row` draws the row of one item, given its position.
pub(super) fn one_stop_list<'a, T>(
    ui: &mut Ui,
    items: &'a [T],
    rows: &[Id],
    chosen: usize,
    input: ListInput,
    mut row: impl FnMut(&mut Ui, usize, &'a T, TabStop) -> Response,
) -> ListUse<'a, T> {
    let at_row = |wanted: Id| rows.iter().position(|&id| id == wanted);
    // The row given the focus must be the stop when it is next drawn, or it
    // gives the focus up.
    let focused_at = input.focus.and_then(at_row);
    let lost = input.focus.is_some() && focused_at.is_none();
    let stop = focused_at.unwrap_or(chosen);
    let mut keyed = input.chose.and_then(at_row).and_then(|at| items.get(at));

    let mut drawn = Vec::with_capacity(items.len());
    let mut clicked = None;
    let mut hovered = None;
    let mut focus_next = None;
    for ((at, item), &row_id) in items.iter().enumerate().zip(rows) {
        // A disabled list has no stop: egui would offer assistive technology
        // the focus on one.
        let tab_stop = if at == stop && ui.is_enabled() {
            TabStop::Stop
        } else {
            TabStop::Skipped
        };
        let scope = egui::UiBuilder::new().scope_id(row_id);
        let response = ui
            .scope_builder(scope, |ui| keep_in_view(row(ui, at, item, tab_stop)))
            .inner;
        drawn.push(DrawnRow {
            row: row_id,
            response: response.id,
        });
        if response.hovered() {
            hovered = Some(item);
        }
        if response.clicked() {
            clicked = Some((response.id, item));
        }
    }
    // egui leaves the focus on no row after a click: it takes it from the row
    // that had it, and does not give it to the one clicked.
    if let Some((id, _)) = clicked
        && input.focus.is_some()
    {
        focus_next = Some(id);
    }
    if lost && ui.is_enabled() {
        focus_next = drawn.get(chosen).map(|row| row.response);
    }
    if input.listening == Listening::Held {
        if clicked.is_some() && input.focus.is_some() {
            focus_next = drawn.get(stop).map(|row| row.response);
        }
        clicked = None;
        keyed = None;
    }
    if let Some(id) = focus_next {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    let focused = ui.memory(egui::Memory::focused).and_then(|focused| {
        let at = drawn.iter().position(|row| row.response == focused)?;
        items.get(at).map(|item| (focused, item))
    });
    ui.data_mut(|data| data.insert_temp(input.memory, drawn));
    ListUse {
        focus_move: if lost {
            FocusMove::FromGone
        } else {
            FocusMove::None
        },
        clicked: clicked.map(|(_, item)| item),
        keyed,
        focused,
        hovered,
    }
}

/// What the keys of one frame did to the lists, built up one event at a time.
#[derive(Debug)]
struct ListKeys<const N: usize> {
    listening: Listening,
    /// The list, and the row in it, that have the focus afterwards.
    focus: Option<(usize, usize)>,
    /// The row each list had the focus on at an Enter or Space handled here.
    chose: [Option<usize>; N],
    /// Whether the keyboard, or assistive technology, was used to move in a
    /// list: also when the focus was already where it was asked to go.
    moved: Use,
    /// Events acted on here, which egui must not act on as well.
    handled: Vec<usize>,
    /// Presses left to egui so far, each with the way of the Tab it came
    /// after, if any.
    left: Vec<(usize, Option<FocusDirection>)>,
    /// The way egui moves the focus for the last Tab, while it still stands.
    tab: Option<FocusDirection>,
    /// egui acts on the last arrow or Tab of a frame, and on no other. Set
    /// when that is not where the focus should go.
    replace_move: bool,
}

impl<const N: usize> ListKeys<N> {
    const fn new(focus: Option<(usize, usize)>, listening: Listening) -> Self {
        Self {
            listening,
            focus,
            chose: [None; N],
            moved: Use::Idle,
            handled: Vec::new(),
            left: Vec::new(),
            tab: None,
            replace_move: false,
        }
    }

    /// A request to focus `row`, which undoes any Tab before it. A press left
    /// to egui before it would click that row, so egui does not get it.
    fn request(&mut self, index: usize, row: (usize, usize)) {
        self.focus = Some(row);
        if self.listening == Listening::Choosing {
            self.moved = Use::Used;
        }
        self.handled.push(index);
        self.handled
            .extend(self.left.drain(..).map(|(index, _)| index));
        self.tab = None;
        self.replace_move = true;
    }

    /// One key press. `lengths` holds the number of rows of each list.
    fn press(&mut self, index: usize, key: Key, modifiers: egui::Modifiers, lengths: [usize; N]) {
        match key {
            Key::Tab if !modifiers.any() || modifiers.shift_only() => {
                self.tab = Some(if modifiers.shift {
                    FocusDirection::Previous
                } else {
                    FocusDirection::Next
                });
                self.replace_move = false;
            }
            // Whatever the modifiers, as egui's own click from a key.
            Key::Enter | Key::Space => match (self.focus, self.tab) {
                (Some((list, row)), None) => {
                    // A held list drops the choice, and egui never sees it.
                    self.chose[list] = Some(row);
                    self.handled.push(index);
                }
                (_, tab) => self.left.push((index, tab)),
            },
            Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
                if !modifiers.any() =>
            {
                self.replace_move |= !matches!(key, Key::Home | Key::End);
                if let (Some((list, row)), None, Listening::Choosing) =
                    (&mut self.focus, self.tab, self.listening)
                {
                    self.moved = Use::Used;
                    let last = lengths[*list].saturating_sub(1);
                    *row = match key {
                        Key::ArrowUp => row.saturating_sub(1),
                        Key::ArrowDown => row.saturating_add(1).min(last),
                        Key::Home => 0,
                        Key::End => last,
                        _ => *row,
                    };
                }
            }
            _ => {}
        }
    }

    /// The events egui must not see.
    fn swallowed(&self) -> Vec<usize> {
        // egui moves the focus backwards only on the next frame, so a press
        // left to it would click the row being left.
        let goes_back = |tab| tab == FocusDirection::Previous;
        let at_the_end = self.tab.is_some_and(goes_back);
        let backwards = self
            .left
            .iter()
            .filter(|&&(_, tab)| {
                // Without a list's focus, a Tab is not leaving a list.
                self.focus.is_some() && tab.is_some_and(|tab| at_the_end || goes_back(tab))
            })
            .map(|&(index, _)| index);
        self.handled.iter().copied().chain(backwards).collect()
    }
}

/// Act in order on the keys, and on the requests to focus a row, of one frame.
/// `lists` holds the rows each list drew last.
///
/// Up, Down, Home and End move the focus within its list and stop at the ends,
/// and no arrow takes it out. Enter and Space choose. A request from assistive
/// technology moves the focus to any row of any list. After a Tab the other
/// keys are not for the list being left: movement is ignored, and Enter and
/// Space stay with egui. egui moves the focus once however many Tabs a frame
/// holds, the way the last one went.
fn keys_in_lists<const N: usize>(
    ui: &Ui,
    lists: [&[DrawnRow]; N],
    listening: Listening,
) -> ListKeys<N> {
    if !ui.is_enabled() {
        return ListKeys::new(None, listening);
    }
    let row_of = |wanted: &dyn Fn(Id) -> bool| {
        lists.iter().enumerate().find_map(|(list, rows)| {
            let row = rows.iter().position(|row| wanted(row.response))?;
            Some((list, row))
        })
    };
    let had = ui
        .memory(egui::Memory::focused)
        .and_then(|focused| row_of(&|id| id == focused));
    let lengths = lists.map(<[DrawnRow]>::len);

    let mut keys = ListKeys::new(had, listening);
    ui.input(|input| {
        for (index, event) in input.events.iter().enumerate() {
            match event {
                Event::AccessKitActionRequest(request) if request.action == Action::Focus => {
                    let target = request.target_node;
                    if let Some(row) = row_of(&|id| id.accesskit_id() == target) {
                        keys.request(index, row);
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => keys.press(index, *key, *modifiers, lengths),
                _ => {}
            }
        }
    });

    let swallowed = keys.swallowed();
    if !swallowed.is_empty() {
        ui.input_mut(|input| {
            let mut index = 0;
            input.events.retain(|_| {
                let keep = !swallowed.contains(&index);
                index += 1;
                keep
            });
        });
    }
    let Some((list, row)) = keys.focus else {
        return keys;
    };
    if keys.focus != had
        && let Some(drawn) = lists[list].get(row)
    {
        ui.memory_mut(|memory| memory.request_focus(drawn.response));
    }
    // egui also moves the focus on an arrow, which would take it out of the
    // list. A widget's event filter cannot prevent that for an arrow pressed
    // in the frame after it gains the focus, because the filter is not in
    // force yet, so the move is replaced instead: by none, or by that of a Tab
    // the arrow came after.
    if keys.replace_move {
        ui.memory_mut(|memory| memory.move_focus(keys.tab.unwrap_or(FocusDirection::None)));
    }
    keys
}

/// Paint a small colored rectangle as an inline swatch.
fn color_swatch(ui: &mut Ui, (r, g, b): (u8, u8, u8), size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
}

/// Render a compact color preview strip for the given theme.
fn show_theme_preview(ui: &mut Ui, theme: &ThemePalette) {
    let swatch_size = egui::vec2(16.0, 16.0);

    // Foreground / Background swatches.
    ui.horizontal(|ui| {
        ui.label("FG:");
        color_swatch(ui, theme.foreground, swatch_size);
        ui.add_space(4.0);
        ui.label("BG:");
        color_swatch(ui, theme.background, swatch_size);
        ui.add_space(4.0);
        ui.label("Cursor:");
        color_swatch(ui, theme.cursor, swatch_size);
    });
    ui.add_space(4.0);

    // 16 ANSI color swatches in two rows (normal + bright).
    ui.label("ANSI Colors:");
    ui.horizontal(|ui| {
        for color in &theme.ansi[..8] {
            color_swatch(ui, *color, swatch_size);
        }
    });
    ui.horizontal(|ui| {
        for color in &theme.ansi[8..] {
            color_swatch(ui, *color, swatch_size);
        }
    });
}

#[cfg(test)]
pub(in crate::gui) mod tests {
    //! Every test drives the real Settings window. A row is told apart from the
    //! row of the same name in the other list by where it is painted, and
    //! followed from then on by its `AccessKit` id.

    use std::path::PathBuf;

    use egui::accesskit::{Node, NodeId, Toggled, TreeUpdate};
    use egui::{Event, Key, Modifiers};
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{self, Config, ThemeConfig};

    use super::*;
    use crate::gui::settings::{SettingsAction, SettingsModal, SettingsTab};
    use crate::gui::visual_preview::{PreviewTrigger, PreviewedTheme, VisualPreview};

    /// A window tall enough for both lists, and one that is not.
    const TALL: egui::Vec2 = egui::vec2(900.0, 4000.0);
    const SHORT: egui::Vec2 = egui::vec2(900.0, 500.0);

    /// Which list a row is in: the order their names are painted in.
    const DARK: usize = 0;
    const LIGHT: usize = 1;

    pub(in crate::gui) struct Painted {
        pub(in crate::gui) text: String,
        pub(in crate::gui) place: egui::Rect,
        pub(in crate::gui) clip: egui::Rect,
    }

    // ── Finding a control by its name ────────────────────────────────
    //
    // The nodes of a tree come in the order of a hash map, which differs
    // between toolchains. So a name never picks one of several.

    /// The node called `label` among `ids`, if there is one and no other.
    fn only_one(
        tree: &TreeUpdate,
        label: &str,
        ids: impl Iterator<Item = NodeId>,
    ) -> Option<NodeId> {
        let found: Vec<NodeId> = ids
            .filter(|&id| node_of(tree, id).label() == Some(label))
            .collect();
        assert!(
            found.len() <= 1,
            "{} controls are called {label:?}, so the name picks none",
            found.len()
        );
        found.first().copied()
    }

    fn node_of(tree: &TreeUpdate, id: NodeId) -> &Node {
        tree.nodes
            .iter()
            .find_map(|(node_id, node)| (*node_id == id).then_some(node))
            .expect("the node is in the tree")
    }

    /// The only control called `label`.
    pub(in crate::gui) fn the_control(tree: &TreeUpdate, label: &str) -> NodeId {
        only_one(tree, label, tree.nodes.iter().map(|(id, _)| *id))
            .unwrap_or_else(|| panic!("no control is called {label:?}"))
    }

    /// The button called `label` of the prompt about unsaved changes, if the
    /// prompt is up. The bottom row has a Cancel of its own.
    pub(in crate::gui) fn prompt_button(tree: &TreeUpdate, label: &str) -> Option<NodeId> {
        let prompt = only_one(
            tree,
            "Unsaved changes",
            tree.nodes.iter().map(|(id, _)| *id),
        )?;
        let mut inside = vec![prompt];
        let mut next = 0;
        while let Some(&id) = inside.get(next) {
            inside.extend_from_slice(node_of(tree, id).children());
            next += 1;
        }
        only_one(tree, label, inside.into_iter())
    }

    pub(in crate::gui) struct Window {
        pub(in crate::gui) ctx: egui::Context,
        pub(in crate::gui) modal: SettingsModal,
        pub(in crate::gui) tree: Option<TreeUpdate>,
        pub(in crate::gui) painted: Vec<Painted>,
        pub(in crate::gui) fills: Vec<egui::Color32>,
        pub(in crate::gui) rects: Vec<egui::epaint::RectShape>,
        pub(in crate::gui) size: egui::Vec2,
        /// Everything the window has asked of its caller.
        pub(in crate::gui) actions: Vec<SettingsAction>,
        /// egui's clock, in seconds.
        pub(in crate::gui) clock: f64,
        /// How soon the last frame asked to be followed by another.
        pub(in crate::gui) repaint: Duration,
        pub(in crate::gui) path: PathBuf,
        pub(in crate::gui) _dir: tempfile::TempDir,
    }

    fn collect(shape: &egui::epaint::Shape, clip: egui::Rect, window: &mut Window) {
        match shape {
            egui::epaint::Shape::Text(text) => window.painted.push(Painted {
                text: text.galley.text().to_owned(),
                place: text.visual_bounding_rect(),
                clip,
            }),
            egui::epaint::Shape::Rect(rect) => {
                window.fills.push(rect.fill);
                window.rects.push(rect.clone());
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect(inner, clip, window);
                }
            }
            _ => {}
        }
    }

    impl Window {
        /// Settings opened on a config file holding `toml`, on the Theme tab.
        pub(in crate::gui) fn open(toml: &str) -> Self {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let path = dir.path().join("config.toml");
            std::fs::write(&path, toml).expect("write the config");
            let loaded: Config = config::load_config(Some(&path)).expect("the config loads");
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            // Nothing to wait for but what a test is about.
            ctx.all_styles_mut(|style| {
                style.animation_time = 0.0;
                style.scroll_animation = egui::style::ScrollAnimation::none();
            });
            let mut modal = SettingsModal::new(Some(path.clone()));
            modal.open(&loaded, Vec::new());
            modal.set_active_tab(SettingsTab::Theme);
            let mut window = Self {
                ctx,
                modal,
                tree: None,
                painted: Vec::new(),
                fills: Vec::new(),
                rects: Vec::new(),
                size: TALL,
                actions: Vec::new(),
                clock: 0.0,
                repaint: Duration::MAX,
                path,
                _dir: dir,
            };
            window.settle();
            window
        }

        /// One frame, `seconds` after the last.
        pub(in crate::gui) fn frame_after(&mut self, seconds: f64, events: Vec<Event>) {
            self.clock += seconds;
            let input = egui::RawInput {
                time: Some(self.clock),
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                ..Default::default()
            };
            let modal = &mut self.modal;
            let actions = &mut self.actions;
            let mut output = self.ctx.run_ui(input, |ui| {
                let action = modal.show_standalone(ui.ctx());
                if action != SettingsAction::None {
                    actions.push(action);
                }
            });
            self.painted.clear();
            self.fills.clear();
            self.rects.clear();
            for clipped in std::mem::take(&mut output.shapes) {
                collect(&clipped.shape, clipped.clip_rect, self);
            }
            if let Some(tree) = output.platform_output.accesskit_update.take() {
                self.tree = Some(tree);
            }
            self.repaint = output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
            output.drop_without_applying_deltas();
        }

        pub(in crate::gui) fn frame(&mut self, events: Vec<Event>) {
            self.frame_after(1.0 / 60.0, events);
        }

        /// Draw until nothing is still to happen: egui asks for no frame soon,
        /// which covers a focus that moves or a row that scrolls a frame late,
        /// and the wait for a preview.
        pub(in crate::gui) fn settle(&mut self) {
            /// Past what a preview waits to settle, and short of a cursor's
            /// blink.
            const SOON: Duration = Duration::from_millis(250);

            self.frame(Vec::new());
            for _ in 0..40 {
                // A preview held back by the last change asks for a later
                // frame than `SOON`.
                let held = self.modal.theme_pointed_is_waiting();
                if self.repaint > SOON && !held {
                    break;
                }
                let wait = self.repaint.as_secs_f64().clamp(1.0 / 60.0, 0.5);
                self.frame_after(wait, Vec::new());
            }
        }

        pub(in crate::gui) fn key_with(&mut self, key: Key, modifiers: Modifiers) {
            let event = |pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event(true), event(false)]);
            self.settle();
        }

        pub(in crate::gui) fn key(&mut self, key: Key) {
            self.key_with(key, Modifiers::NONE);
        }

        pub(in crate::gui) fn click(&mut self, pos: egui::Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(Vec::new());
            self.frame(vec![button(false)]);
            self.settle();
        }

        /// The `nth` painting of `text`, from the top.
        pub(in crate::gui) fn painted(&self, text: &str, nth: usize) -> &Painted {
            self.painted
                .iter()
                .filter(|painted| painted.text == text)
                .nth(nth)
                .unwrap_or_else(|| panic!("{text:?} is not painted {} times", nth + 1))
        }

        pub(in crate::gui) fn shows(&self, text: &str) -> bool {
            self.painted.iter().any(|painted| painted.text == text)
        }

        pub(in crate::gui) fn node(&self, id: NodeId) -> &Node {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            tree.nodes
                .iter()
                .find_map(|(node_id, node)| (*node_id == id).then_some(node))
                .expect("the node is in the tree")
        }

        pub(in crate::gui) fn bounds(&self, id: NodeId) -> egui::Rect {
            let bounds = self.node(id).bounds().expect("the node has bounds");
            let point = |x: f64, y: f64| {
                use conv2::ConvUtil;
                egui::pos2(
                    x.approx_as::<f32>().expect("finite"),
                    y.approx_as::<f32>().expect("finite"),
                )
            };
            egui::Rect::from_min_max(point(bounds.x0, bounds.y0), point(bounds.x1, bounds.y1))
        }

        /// The row called `name` in `list`. The window must be showing both.
        pub(in crate::gui) fn row(&self, list: usize, name: &str) -> NodeId {
            let at = self.painted(name, list).place.center();
            let tree = self.tree.as_ref().expect("an accessibility tree");
            let rows: Vec<NodeId> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.toggled().is_some() && node.bounds().is_some())
                .map(|(id, _)| *id)
                .filter(|id| self.bounds(*id).contains(at))
                .collect();
            assert_eq!(rows.len(), 1, "one row at {name:?}");
            rows[0]
        }

        pub(in crate::gui) fn is_selected(&self, row: NodeId) -> bool {
            self.node(row).toggled() == Some(Toggled::True)
        }

        pub(in crate::gui) fn focus(&self) -> NodeId {
            self.tree.as_ref().expect("an accessibility tree").focus
        }

        /// Press Tab until `control` has the focus.
        pub(in crate::gui) fn tab_to(&mut self, control: NodeId) {
            for _ in 0..40 {
                self.key(Key::Tab);
                if self.focus() == control {
                    return;
                }
            }
            panic!("Tab never reached the control");
        }

        /// Tab to the list `row` is in, then move to it with the arrows.
        pub(in crate::gui) fn focus_row(&mut self, list: usize, row: NodeId) {
            let rows = self.rows(list);
            for _ in 0..40 {
                if rows.contains(&self.focus()) {
                    break;
                }
                self.key(Key::Tab);
            }
            assert!(rows.contains(&self.focus()), "Tab never reached the list");
            self.key(Key::Home);
            for _ in 0..rows.len() {
                if self.focus() == row {
                    return;
                }
                self.key(Key::ArrowDown);
            }
            panic!("the arrows never reached the row");
        }

        /// Tab to the dark list and go to its first row, `first`. Unlike
        /// [`Self::focus_row`], this needs no row to be painted beforehand.
        pub(in crate::gui) fn enter_dark_list_at_the_top(&mut self, first: NodeId) {
            self.tab_to(self.control("Auto (follow OS)"));
            self.key(Key::Tab);
            self.key(Key::Home);
            assert_eq!(self.focus(), first);
        }

        /// Every row of `list`, top to bottom. The window must be showing both.
        pub(in crate::gui) fn rows(&self, list: usize) -> Vec<NodeId> {
            themes::all_themes()
                .iter()
                .map(|theme| self.row(list, &theme.name))
                .collect()
        }

        /// The control called `name`.
        pub(in crate::gui) fn control(&self, name: &str) -> NodeId {
            the_control(self.tree.as_ref().expect("an accessibility tree"), name)
        }

        /// One frame holding `keys`, pressed in turn.
        pub(in crate::gui) fn press(&mut self, keys: &[(Key, Modifiers)]) {
            let events = keys
                .iter()
                .map(|&(key, modifiers)| Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                })
                .collect();
            self.frame(events);
        }

        /// Whether the whole height of `row` is on screen. A row's label is
        /// clipped to the scrolled area vertically, but to the row's own
        /// content across, so only the height says anything.
        pub(in crate::gui) fn is_in_view(&self, row: NodeId) -> bool {
            let bounds = self.bounds(row);
            self.painted.iter().any(|painted| {
                let shown = painted.clip.y_range().expand(0.5);
                bounds.contains(painted.place.center())
                    && shown.contains(bounds.top())
                    && shown.contains(bounds.bottom())
            })
        }

        pub(in crate::gui) fn theme(&self) -> &ThemeConfig {
            &self.modal.applied_config().theme
        }

        /// Move the pointer onto `pos`.
        pub(in crate::gui) fn hover(&mut self, pos: egui::Pos2) {
            self.frame(vec![Event::PointerMoved(pos - egui::vec2(1.0, 0.0))]);
            self.frame(vec![Event::PointerMoved(pos)]);
            self.settle();
        }

        pub(in crate::gui) fn hover_row(&mut self, list: usize, name: &str) {
            self.hover(self.bounds(self.row(list, name)).center());
        }

        /// Move the pointer off both lists, onto the mode's label.
        pub(in crate::gui) fn leave(&mut self) {
            self.hover(self.painted("Theme Mode:", 0).place.center());
        }

        /// Whether the prompt about unsaved changes is up.
        pub(in crate::gui) fn is_asking(&self) -> bool {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            prompt_button(tree, "Discard").is_some()
        }

        /// Press `control` without moving the pointer or the focus.
        pub(in crate::gui) fn activate(&mut self, control: &str) {
            self.press_node(self.control(control));
        }

        /// Press the prompt's `button`.
        pub(in crate::gui) fn answer(&mut self, button: &str) {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            let id = prompt_button(tree, button).expect("the prompt is up");
            self.press_node(id);
        }

        fn press_node(&mut self, id: NodeId) {
            let request = egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: id,
                data: None,
            };
            self.frame(vec![Event::AccessKitActionRequest(request)]);
            self.settle();
        }

        /// The last preview asked for.
        pub(in crate::gui) fn preview(&self) -> Option<(&VisualPreview, PreviewTrigger)> {
            self.actions.iter().rev().find_map(|action| match action {
                SettingsAction::Preview(preview, trigger) => Some((preview, *trigger)),
                _ => None,
            })
        }

        /// The theme last previewed, and where it came from.
        fn previewed(&self) -> Option<(&str, ThemeSource)> {
            self.preview().map(|(preview, _)| shown(preview))
        }

        pub(in crate::gui) fn saved(&self) -> String {
            std::fs::read_to_string(&self.path).expect("read the config")
        }
    }

    /// Where a previewed theme came from.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ThemeSource {
        Config,
        Pointed,
    }

    /// The theme `preview` shows in a window that prefers dark, as the
    /// Settings window of these tests does, and where it came from.
    fn shown(preview: &VisualPreview) -> (&str, ThemeSource) {
        let source = match preview.theme {
            PreviewedTheme::Pointed(_) => ThemeSource::Pointed,
            PreviewedTheme::Configured { .. } => ThemeSource::Config,
        };
        (&preview.theme.palette(ColorScheme::Dark).slug, source)
    }

    /// What is previewed while the theme at `slug` is pointed at.
    fn pointed(slug: &str) -> (&str, ThemeSource) {
        (slug, ThemeSource::Pointed)
    }

    /// What is previewed when the draft is shown again.
    fn drafted(slug: &str) -> (&str, ThemeSource) {
        (slug, ThemeSource::Config)
    }

    /// The default dark theme, which [`Window::open`] with no config shows.
    const DEFAULT: &str = "catppuccin-mocha";

    #[test]
    fn pointing_at_a_theme_previews_it_and_leaving_the_lists_ends_that() {
        let mut window = Window::open("");
        assert_eq!(window.previewed(), None);

        window.hover_row(DARK, "Dracula");
        assert_eq!(window.previewed(), Some(pointed("dracula")));
        // A light theme, though the window is in dark mode.
        window.hover_row(LIGHT, "Nord");
        assert_eq!(window.previewed(), Some(pointed("nord")));
        // The committed theme is pointed at like any other.
        window.hover_row(DARK, "Catppuccin Mocha");
        assert_eq!(window.previewed(), Some(pointed(DEFAULT)));
        assert!(!window.modal.has_unsaved_changes());
        assert_eq!(window.theme().dark_name, DEFAULT);
        assert_eq!(window.theme().light_name, "catppuccin-latte");

        window.leave();
        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
        assert_eq!(window.saved(), "", "pointing saved nothing");
    }

    #[test]
    fn leaving_the_lists_goes_back_to_the_draft_not_to_the_committed_theme() {
        let mut window = Window::open("");
        window.click(window.painted("Dracula", DARK).place.center());
        window.hover_row(DARK, "Nord");
        assert_eq!(window.previewed(), Some(pointed("nord")));

        window.leave();

        assert_eq!(window.previewed(), Some(drafted("dracula")));
    }

    #[test]
    fn the_gap_between_two_rows_is_still_the_list() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        let (above, below) = (window.bounds(rows[3]), window.bounds(rows[4]));
        let gap = egui::pos2(above.center().x, above.bottom().midpoint(below.top()));
        assert!(!above.contains(gap) && !below.contains(gap), "setup: a gap");
        window.hover(above.center());

        window.hover(gap);

        assert!(matches!(
            window.previewed(),
            Some((_, ThemeSource::Pointed))
        ));
    }

    #[test]
    fn moving_to_a_theme_with_the_keyboard_previews_it() {
        let mut window = Window::open("");
        let auto = window.control("Auto (follow OS)");
        let themes = themes::all_themes();
        window.tab_to(auto);

        window.key(Key::Tab);
        assert_eq!(window.previewed(), Some(pointed(DEFAULT)));
        window.key(Key::Home);
        assert_eq!(window.previewed(), Some(pointed(&themes[0].slug)));
        window.key(Key::ArrowDown);
        assert_eq!(window.previewed(), Some(pointed(&themes[1].slug)));
        window.key(Key::Tab);
        assert_eq!(window.previewed(), Some(pointed("catppuccin-latte")));
        assert!(!window.modal.has_unsaved_changes());

        window.key(Key::Tab);
        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
    }

    #[test]
    fn the_device_used_last_decides_what_is_previewed() {
        let mut window = Window::open("");
        let themes = themes::all_themes();
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[1]);

        window.hover_row(DARK, "Nord");
        assert_eq!(window.previewed(), Some(pointed("nord")));
        // The pointer rests on its row.
        window.key(Key::ArrowDown);
        assert_eq!(window.previewed(), Some(pointed(&themes[2].slug)));
        window.hover_row(DARK, "Dracula");
        assert_eq!(window.previewed(), Some(pointed("dracula")));
        // Off the lists, the row with the keyboard focus is previewed.
        window.leave();
        assert_eq!(window.previewed(), Some(pointed(&themes[2].slug)));
    }

    #[test]
    fn a_row_that_scrolls_under_a_resting_pointer_is_not_previewed() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.size = SHORT;
        window.settle();
        window.enter_dark_list_at_the_top(rows[0]);
        let resting = window.bounds(rows[2]).center();
        window.hover(resting);
        assert_eq!(
            window.previewed(),
            Some(pointed(&themes::all_themes()[2].slug))
        );

        window.key(Key::End);

        let under = rows
            .iter()
            .position(|row| window.bounds(*row).contains(resting));
        assert!(under.is_some_and(|at| at > 2), "setup: {under:?}");
        let last = themes::all_themes().last().expect("there are themes");
        assert_eq!(window.previewed(), Some(pointed(&last.slug)));
    }

    #[test]
    fn scrolling_the_wheel_over_a_row_gives_the_preview_to_the_pointer() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.size = SHORT;
        window.settle();
        window.enter_dark_list_at_the_top(rows[0]);
        window.hover(window.bounds(rows[2]).center());
        window.key(Key::ArrowDown);
        let keyboard = &*themes::all_themes()[1].slug;
        assert_eq!(window.previewed(), Some(pointed(keyboard)));

        window.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }]);
        window.settle();

        assert_ne!(window.previewed(), Some(pointed(keyboard)));
        assert!(matches!(
            window.previewed(),
            Some((_, ThemeSource::Pointed))
        ));
    }

    #[test]
    fn focus_leaving_the_lists_ends_the_preview_until_the_pointer_moves() {
        let mut window = Window::open("");
        let auto = window.control("Auto (follow OS)");
        window.hover_row(DARK, "Nord");
        window.tab_to(auto);
        window.key(Key::Tab);
        assert_eq!(window.previewed(), Some(pointed(DEFAULT)));

        window.key_with(Key::Tab, Modifiers::SHIFT);
        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));

        window.hover_row(DARK, "Dracula");
        assert_eq!(window.previewed(), Some(pointed("dracula")));
    }

    #[test]
    fn cancel_and_close_with_a_row_pointed_at_preview_the_committed_theme() {
        for close in [false, true] {
            let mut window = Window::open("");
            window.click(window.painted("Dracula", DARK).place.center());
            window.hover_row(DARK, "Nord");

            if close {
                assert!(!window.modal.request_close(), "there is an edit");
                window.settle();
            } else {
                window.activate("Cancel");
            }
            window.answer("Discard");

            assert!(!window.modal.is_open);
            let (preview, trigger) = window.preview().expect("a preview");
            assert_eq!(trigger, PreviewTrigger::Revert);
            assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
            assert_eq!(preview, window.modal.committed_preview());
            assert_eq!(window.saved(), "");
        }
    }

    #[test]
    fn closing_an_unedited_window_with_a_row_pointed_at_ends_the_preview() {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");

        window.activate("Cancel");

        assert!(!window.modal.is_open);
        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
        window.modal.open(&Config::default(), Vec::new());
        window.modal.set_active_tab(SettingsTab::Theme);
        window.actions.clear();
        window.frame(Vec::new());
        assert_eq!(window.previewed(), None);
    }

    #[test]
    fn apply_saves_the_drafted_theme_and_previews_nothing_until_the_pointer_moves() {
        let mut window = Window::open("");
        window.click(window.painted("Dracula", DARK).place.center());
        window.hover_row(DARK, "Nord");
        window.actions.clear();

        window.activate("Apply");

        assert_eq!(window.actions.first(), Some(&SettingsAction::Applied));
        assert!(window.saved().contains("dracula"), "{}", window.saved());
        assert!(!window.saved().contains("nord"), "{}", window.saved());
        let committed = window.modal.committed_preview();
        assert_eq!(shown(committed), drafted("dracula"));
        assert_eq!(pointed_previews(&window), Vec::<&str>::new());

        nudge(&mut window, DARK, "Nord");
        assert_eq!(window.previewed(), Some(pointed("nord")));
    }

    /// Move the pointer a little on the row of `theme`.
    fn nudge(window: &mut Window, list: usize, theme: &str) {
        let row = window.row(list, theme);
        let at = window.bounds(row).center() + egui::vec2(1.0, 0.0);
        window.frame(vec![Event::PointerMoved(at)]);
        window.settle();
    }

    #[test]
    fn a_mode_that_resolves_to_the_same_theme_is_previewed() {
        let mut window = Window::open("[theme]\nmode = \"auto\"\n");

        window.click(window.painted("Dark", 0).place.center());

        let (preview, trigger) = window.preview().expect("a preview");
        assert_eq!(trigger, PreviewTrigger::Edit);
        assert!(matches!(
            preview.theme,
            PreviewedTheme::Configured {
                mode: ThemeMode::Dark,
                ..
            }
        ));
        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
    }

    /// Every theme previewed, in order, that was pointed at.
    fn pointed_previews(window: &Window) -> Vec<&str> {
        window
            .actions
            .iter()
            .filter_map(|action| match action {
                SettingsAction::Preview(preview, _) => {
                    let (slug, source) = shown(preview);
                    (source == ThemeSource::Pointed).then_some(slug)
                }
                _ => None,
            })
            .collect()
    }

    fn moved(window: &Window, list: usize, at: usize) -> Vec<Event> {
        let row = window.row(list, &themes::all_themes()[at].name);
        vec![Event::PointerMoved(window.bounds(row).center())]
    }

    fn pressed(key: Key, repeat: bool) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }]
    }

    #[test]
    fn a_sweep_of_the_pointer_previews_only_the_row_it_stops_on() {
        let mut window = Window::open("");
        for list in [DARK, LIGHT] {
            window.leave();
            window.actions.clear();
            for at in 0..10 {
                window.frame_after(0.05, moved(&window, list, at));
            }
            assert_eq!(window.actions, [], "while it moves");
            window.settle();
            assert_eq!(pointed_previews(&window), [&*themes::all_themes()[9].slug]);
            assert_eq!(window.actions.len(), 1);
        }
    }

    #[test]
    fn a_held_arrow_previews_only_the_row_it_stops_on() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[0]);
        window.actions.clear();

        window.frame_after(0.05, pressed(Key::ArrowDown, false));
        for _ in 0..9 {
            window.frame_after(0.033, pressed(Key::ArrowDown, true));
        }
        assert_eq!(window.focus(), rows[10], "setup");
        assert_eq!(window.actions, [], "while it is held");

        window.settle();
        assert_eq!(pointed_previews(&window), [&*themes::all_themes()[10].slug]);
        assert_eq!(window.actions.len(), 1);
    }

    #[test]
    fn a_pointed_theme_is_previewed_once_after_two_hundred_milliseconds() {
        let mut window = Window::open("");
        let themes = themes::all_themes();
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[3]);
        // Long after the last preview, which the walk here changed.
        window.frame_after(1.0, Vec::new());
        window.actions.clear();

        window.frame(pressed(Key::ArrowDown, false));
        for _ in 0..8 {
            window.frame(Vec::new());
        }
        assert!(
            window.repaint > Duration::ZERO && window.repaint <= Duration::from_millis(200),
            "a frame is asked for when it is due: {:?}",
            window.repaint
        );
        window.frame_after(0.05, Vec::new());
        assert_eq!(window.actions, [], "under 200 ms");
        window.frame_after(0.025, Vec::new());
        assert_eq!(pointed_previews(&window), [&*themes[4].slug]);

        window.settle();
        assert_eq!(window.actions.len(), 1);
        assert_eq!(window.repaint, Duration::MAX, "nothing waits");

        // Moving within one row sends nothing more.
        window.hover_row(DARK, &themes[6].name);
        let row = window.row(DARK, &themes[6].name);
        let within = window.bounds(row).center() + egui::vec2(20.0, 1.0);
        window.frame_after(0.3, vec![Event::PointerMoved(within)]);
        window.settle();
        assert_eq!(
            pointed_previews(&window),
            [&*themes[4].slug, &*themes[6].slug]
        );
    }

    #[test]
    fn leaving_before_the_pointed_theme_settles_previews_nothing() {
        let mut window = Window::open("");
        let events = moved(&window, DARK, 3);
        window.frame(vec![Event::PointerMoved(egui::pos2(1.0, 1.0))]);
        window.frame(events);
        let label = window.painted("Theme Mode:", 0).place.center();
        window.frame_after(0.05, vec![Event::PointerMoved(label)]);
        window.settle();

        assert_eq!(window.actions, []);
        assert_eq!(window.repaint, Duration::MAX);
    }

    #[test]
    fn choosing_shows_the_theme_at_once() {
        // By Enter, in the frame after the arrow that reached the row.
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[0]);
        window.actions.clear();
        window.frame(pressed(Key::ArrowDown, false));
        assert_eq!(window.actions, []);
        window.frame(pressed(Key::Enter, false));
        assert_eq!(
            window.previewed(),
            Some(pointed(&themes::all_themes()[1].slug))
        );

        // By a click, in the frame it is released.
        let mut window = Window::open("");
        let row = window.row(DARK, "Nord");
        let at = window.bounds(row).center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        window.frame(vec![Event::PointerMoved(at), button(true)]);
        assert_eq!(window.actions, []);
        window.frame(vec![button(false)]);
        assert_eq!(window.previewed(), Some(pointed("nord")));
    }

    #[test]
    fn a_mode_change_takes_effect_without_waiting_for_the_pointer() {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");
        window.actions.clear();

        // Reaching the button takes less than the wait.
        window.click(window.painted("Light", 0).place.center());

        assert_eq!(pointed_previews(&window), Vec::<&str>::new());
        assert_eq!(window.previewed(), Some(drafted("catppuccin-latte")));
    }

    #[test]
    fn leaving_the_tab_or_cancelling_drops_what_is_waiting() {
        for cancel in [false, true] {
            let mut window = Window::open("");
            let events = moved(&window, DARK, 3);
            window.frame(vec![Event::PointerMoved(egui::pos2(1.0, 1.0))]);
            window.frame(events);
            // Back again later, the pointer still resting where it was.
            if cancel {
                window.activate("Cancel");
                assert!(!window.modal.is_open);
                window.modal.open(&Config::default(), Vec::new());
            } else {
                window.modal.set_active_tab(SettingsTab::Cursor);
                window.settle();
            }
            window.actions.clear();
            window.modal.set_active_tab(SettingsTab::Theme);
            window.settle();

            assert_eq!(window.actions, [], "cancel: {cancel}");
        }
    }

    /// The position of the focused row in `rows`.
    fn focused_at(window: &Window, rows: &[NodeId]) -> Option<usize> {
        rows.iter().position(|row| *row == window.focus())
    }

    #[test]
    fn the_keys_of_one_frame_are_acted_on_in_order() {
        const ENTER: Key = Key::Enter;
        const SPACE: Key = Key::Space;
        const DOWN: Key = Key::ArrowDown;
        const END: Key = Key::End;
        let themes = themes::all_themes();
        let last = themes.len() - 1;
        // Keys, the row chosen and the row focused, from row 3.
        let cases: [(&[Key], usize, usize); 4] = [
            (&[ENTER, DOWN], 3, 4),
            (&[SPACE, END], 3, last),
            (&[DOWN, ENTER], 4, 4),
            (&[ENTER, DOWN, ENTER], 4, 4),
        ];
        for list in [DARK, LIGHT] {
            for (keys, chosen, focused) in cases {
                let mut window = Window::open("");
                let rows = window.rows(list);
                window.focus_row(list, rows[3]);

                let keys: Vec<_> = keys.iter().map(|&key| (key, Modifiers::NONE)).collect();
                window.press(&keys);
                window.settle();

                let slug = match list {
                    DARK => &window.theme().dark_name,
                    _ => &window.theme().light_name,
                };
                assert_eq!(*slug, themes[chosen].slug, "list {list} {keys:?}");
                assert_eq!(focused_at(&window, &rows), Some(focused), "{keys:?}");
            }
        }
    }

    #[test]
    fn a_choice_then_tab_in_one_frame_chooses_and_leaves() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[3]);

        window.press(&[(Key::Enter, Modifiers::NONE), (Key::Tab, Modifiers::NONE)]);
        window.settle();

        assert_eq!(window.theme().dark_name, themes::all_themes()[3].slug);
        assert_eq!(window.theme().light_name, "catppuccin-latte");
        assert_eq!(window.focus(), window.row(LIGHT, "Catppuccin Latte"));
    }

    #[test]
    fn keys_after_a_tab_in_one_frame_do_not_move_in_the_list_left() {
        const NONE: Modifiers = Modifiers::NONE;
        // A move in the list being left would scroll to the row moved to.
        let after_shift_tab = |then: &[Key]| {
            let mut window = Window::open("");
            let auto = window.control("Auto (follow OS)");
            let rows = window.rows(DARK);
            window.size = SHORT;
            window.settle();
            window.enter_dark_list_at_the_top(rows[0]);
            let mut keys = vec![(Key::Tab, Modifiers::SHIFT)];
            keys.extend(then.iter().map(|&key| (key, NONE)));
            window.press(&keys);
            window.settle();
            assert_eq!(window.focus(), auto);
            window.bounds(rows[0]).top()
        };
        let unmoved = after_shift_tab(&[]);
        for key in [Key::End, Key::ArrowDown] {
            let top = after_shift_tab(&[key]);
            assert!((top - unmoved).abs() < 0.5, "{key:?}: {top} {unmoved}");
        }

        let mut window = Window::open(CHOSEN);
        let dark = window.row(DARK, "Nord");
        let light = window.row(LIGHT, "Gruvbox Light");
        for key in [Key::ArrowDown, Key::End] {
            window.focus_row(DARK, dark);
            window.press(&[(Key::Tab, NONE), (key, NONE)]);
            window.settle();
            assert_eq!(window.focus(), light, "forwards, {key:?}");
        }
        window.press(&[(Key::Tab, Modifiers::SHIFT), (Key::ArrowUp, NONE)]);
        window.settle();
        assert_eq!(window.focus(), dark, "light list backwards");
    }

    #[test]
    fn a_press_after_a_tab_that_goes_back_chooses_nothing() {
        for list in [DARK, LIGHT] {
            for (modifiers, key) in [
                (Modifiers::NONE, Key::Enter),
                (Modifiers::SHIFT, Key::Enter),
                (Modifiers::SHIFT, Key::Space),
            ] {
                let mut window = Window::open("");
                let rows = window.rows(list);
                window.focus_row(list, rows[3]);

                window.press(&[(Key::Tab, modifiers), (key, Modifiers::NONE)]);
                window.settle();

                let case = format!("list {list} {modifiers:?} {key:?}");
                // Forwards off the light list is the first button of the
                // theme editor, which the press is then for.
                let dark = if (list, modifiers) == (LIGHT, Modifiers::NONE) {
                    "Catppuccin Mocha copy"
                } else {
                    DEFAULT
                };
                assert_eq!(window.theme().dark_name, dark, "{case}");
                assert_eq!(window.theme().light_name, "catppuccin-latte", "{case}");
                assert!(!rows.contains(&window.focus()), "{case}");
            }
        }
    }

    /// What one press of `key` sends in a frame.
    fn keypress(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn focus_request(node: NodeId) -> Event {
        Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: node,
            data: None,
        })
    }

    #[test]
    fn a_focus_request_takes_its_place_among_the_keys_of_a_frame() {
        for list in [DARK, LIGHT] {
            let rows = Window::open("").rows(list);
            let ten = focus_request(rows[10]);
            // The events, the row chosen from and the row focused, from row 3.
            let cases = [
                (vec![keypress(Key::Enter), ten.clone()], Some(3), 10),
                (vec![ten.clone(), keypress(Key::Enter)], Some(10), 10),
                (vec![ten.clone(), keypress(Key::ArrowDown)], None, 11),
                (vec![ten.clone(), keypress(Key::ArrowUp)], None, 9),
                (vec![keypress(Key::Tab), ten], None, 10),
            ];
            for (events, chosen, focused) in cases {
                let mut window = Window::open("");
                let rows = window.rows(list);
                window.focus_row(list, rows[3]);
                let case = format!("list {list} {events:?}");

                window.frame(events);
                window.settle();

                assert_eq!(focused_at(&window, &rows), Some(focused), "{case}");
                let slug = match list {
                    DARK => &window.theme().dark_name,
                    _ => &window.theme().light_name,
                };
                let default = [DEFAULT, "catppuccin-latte"][list];
                let expected = chosen.map_or(default, |at| &*themes::all_themes()[at].slug);
                assert_eq!(slug, expected, "{case}");
            }
        }
    }

    #[test]
    fn a_focus_request_works_when_no_row_has_the_focus() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.tab_to(window.control("Auto (follow OS)"));

        // The arrow before the request is not the list's.
        window.frame(vec![
            keypress(Key::ArrowDown),
            focus_request(rows[10]),
            keypress(Key::ArrowDown),
        ]);
        window.settle();

        assert_eq!(focused_at(&window, &rows), Some(11));
        assert!(!window.modal.has_unsaved_changes());

        // Nor is a press: it goes to the button that had the focus, here the
        // mode already in use.
        let mut window = Window::open("[theme]\nmode = \"auto\"\n");
        let rows = window.rows(DARK);
        window.tab_to(window.control("Auto (follow OS)"));
        window.frame(vec![keypress(Key::Enter), focus_request(rows[10])]);
        window.settle();

        assert_eq!(focused_at(&window, &rows), Some(10));
        assert_eq!(window.theme().dark_name, DEFAULT);
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn a_focus_request_for_the_other_list_takes_the_keys_after_it() {
        let mut window = Window::open("");
        let dark = window.rows(DARK);
        let light = window.rows(LIGHT);
        window.focus_row(DARK, dark[3]);

        window.frame(vec![
            keypress(Key::Enter),
            focus_request(light[10]),
            keypress(Key::ArrowDown),
            keypress(Key::Enter),
        ]);
        window.settle();

        let themes = themes::all_themes();
        assert_eq!(window.theme().dark_name, themes[3].slug);
        assert_eq!(window.theme().light_name, themes[11].slug);
        assert_eq!(focused_at(&window, &light), Some(11));
    }

    fn request(window: &mut Window, action: egui::accesskit::Action, node: NodeId) {
        let request = egui::accesskit::ActionRequest {
            action,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: node,
            data: None,
        };
        window.frame(vec![Event::AccessKitActionRequest(request)]);
        window.settle();
    }

    #[test]
    fn every_row_is_a_button_assistive_technology_can_focus_and_click() {
        use egui::accesskit::{Action, Role};
        let mut window = Window::open("");
        window.size = SHORT;
        window.settle();
        let tree = window.tree.as_ref().expect("an accessibility tree");

        for suffix in ["dark theme", "light theme"] {
            for theme in themes::all_themes() {
                let name = format!("{}, {suffix}", theme.name);
                let node = window.node(the_control(tree, &name));
                assert!(node.supports_action(Action::Focus), "{name}");
                assert!(node.supports_action(Action::Click), "{name}");
                assert_eq!(node.role(), Role::Button, "{name}");
            }
        }
    }

    #[test]
    fn a_focus_request_moves_the_focus_to_a_row_tab_skips() {
        use egui::accesskit::Action;
        let mut window = Window::open(CHOSEN);
        let chosen = window.row(DARK, "Nord");
        let other = window.row(DARK, "Dracula");
        let light = window.row(LIGHT, "Nord");

        for row in [other, light, other] {
            request(&mut window, Action::Focus, row);
            assert_eq!(window.focus(), row);
        }
        // It is the list's one stop: a press leaves the list from it, and the
        // list is entered again at the chosen row.
        window.key(Key::Tab);
        assert_eq!(window.focus(), window.row(LIGHT, "Gruvbox Light"));
        window.key_with(Key::Tab, Modifiers::SHIFT);
        assert_eq!(window.focus(), chosen);
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn a_disabled_row_neither_offers_nor_takes_the_focus() {
        use egui::accesskit::Action;
        let mut window = Window::open("managed_by = \"Home Manager\"\n");
        let rows = [window.rows(DARK), window.rows(LIGHT)].concat();

        assert!(
            rows.iter()
                .all(|row| !window.node(*row).supports_action(Action::Focus))
        );
        request(&mut window, Action::Focus, rows[1]);
        assert!(!rows.contains(&window.focus()));
    }

    #[test]
    fn choosing_the_theme_in_use_writes_nothing() {
        let toml = "[theme]\nname = \"gruvbox-dark\"\n";
        let mut window = Window::open(toml);
        let row = window.row(DARK, "Gruvbox Dark");

        window.click(window.painted("Gruvbox Dark", DARK).place.center());
        window.click(window.painted("Catppuccin Latte", LIGHT).place.center());
        window.focus_row(DARK, row);
        window.key(Key::Enter);

        assert_eq!(window.theme().name.as_deref(), Some("gruvbox-dark"));
        assert_eq!(window.theme().dark_name, DEFAULT);
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn the_first_event_of_the_pointer_over_a_row_previews_nothing_until_it_moves() {
        let mut window = Window::open("");
        let events = moved(&window, DARK, 3);
        window.frame(events);
        window.settle();
        assert_eq!(window.actions, []);

        let row = window.row(DARK, &themes::all_themes()[3].name);
        let nudged = window.bounds(row).center() + egui::vec2(1.0, 0.0);
        window.frame(vec![Event::PointerMoved(nudged)]);
        window.settle();
        assert_eq!(pointed_previews(&window), [&*themes::all_themes()[3].slug]);

        // The pointer was used last, so its return needs no movement.
        window.frame(vec![Event::PointerGone]);
        window.settle();
        let events = moved(&window, DARK, 5);
        window.frame(events);
        window.settle();
        assert_eq!(
            window.previewed(),
            Some(pointed(&themes::all_themes()[5].slug))
        );
    }

    #[test]
    fn after_a_reload_nothing_is_previewed_until_the_pointer_moves() {
        let mut window = Window::open("");
        window.modal.sync_from_config(&Config::default());
        window.actions.clear();
        window.frame(Vec::new());
        assert_eq!(window.actions, [], "nothing is pointed at");

        window.hover_row(DARK, "Nord");
        window.modal.sync_from_config(&Config::default());
        window.actions.clear();
        window.settle();
        assert_eq!(window.actions, [], "it has to be pointed at again");

        nudge(&mut window, DARK, "Nord");
        let (_, trigger) = window.preview().expect("a preview");
        assert_eq!(trigger, PreviewTrigger::Edit);
        assert_eq!(window.previewed(), Some(pointed("nord")));
    }

    #[test]
    fn showing_another_tab_ends_the_preview() {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");

        window.modal.set_active_tab(SettingsTab::Cursor);
        window.settle();

        assert_eq!(window.previewed(), Some(drafted(DEFAULT)));
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn a_managed_config_previews_nothing() {
        let mut window = Window::open("managed_by = \"Home Manager\"\n");

        window.hover_row(DARK, "Nord");
        for _ in 0..10 {
            window.key(Key::Tab);
            window.key(Key::ArrowDown);
        }
        window.hover_row(LIGHT, "Dracula");

        assert_eq!(window.previewed(), None);
    }

    fn color((r, g, b): (u8, u8, u8)) -> egui::Color32 {
        egui::Color32::from_rgb(r, g, b)
    }

    fn last_theme() -> &'static str {
        &themes::all_themes().last().expect("there are themes").name
    }

    #[test]
    fn the_two_rows_of_a_theme_are_named_by_their_list() {
        let window = Window::open("");

        for (list, name) in [
            (DARK, "Dracula, dark theme"),
            (LIGHT, "Dracula, light theme"),
        ] {
            // Found by where the plain theme name is painted.
            let row = window.row(list, "Dracula");
            assert_eq!(window.node(row).label(), Some(name));
            assert!(!window.shows(name), "the name is not painted");
        }
    }

    #[test]
    fn a_click_chooses_the_theme_in_the_list_clicked() {
        let mut window = Window::open("");
        let dark = window.row(DARK, "Dracula");
        let light = window.row(LIGHT, "Nord");
        assert!(!window.is_selected(dark));

        window.click(window.painted("Dracula", DARK).place.center());

        assert_eq!(window.theme().dark_name, "dracula");
        assert_eq!(window.theme().light_name, "catppuccin-latte");
        assert!(window.is_selected(dark));

        window.click(window.painted("Nord", LIGHT).place.center());

        assert_eq!(window.theme().light_name, "nord");
        assert_eq!(window.theme().dark_name, "dracula");
        assert!(window.is_selected(light));
    }

    #[test]
    fn enter_and_space_choose_the_focused_theme_in_either_list() {
        for key in [Key::Enter, Key::Space] {
            let mut window = Window::open("");
            let dark = window.row(DARK, "Dracula");
            let light = window.row(LIGHT, "Nord");

            window.focus_row(DARK, dark);
            assert_eq!(window.theme().dark_name, "catppuccin-mocha", "focus alone");
            window.key(key);
            assert_eq!(window.theme().dark_name, "dracula", "{key:?}");

            window.focus_row(LIGHT, light);
            window.key(key);
            assert_eq!(window.theme().light_name, "nord", "{key:?}");
            assert_eq!(window.theme().dark_name, "dracula", "{key:?}");
        }
    }

    #[test]
    fn a_row_reached_by_keyboard_is_scrolled_into_view() {
        let mut window = Window::open("");
        let dark = window.rows(DARK);
        let first = dark[0];
        let last = window.row(LIGHT, last_theme());
        let auto = window.control("Auto (follow OS)");
        window.size = SHORT;
        window.settle();
        assert!(!window.is_in_view(last), "setup: the window is too short");

        window.tab_to(auto);
        window.key(Key::Tab);
        window.key(Key::Tab);
        window.key(Key::End);
        assert_eq!(window.focus(), last);
        assert!(window.is_in_view(last));
        assert!(!window.is_in_view(first));

        window.key(Key::Home);
        let top = window.focus();
        assert!(window.is_in_view(top));
        assert!(!window.is_in_view(last));
        for _ in 0..10 {
            window.key(Key::ArrowDown);
            assert!(window.is_in_view(window.focus()));
        }

        window.key_with(Key::Tab, Modifiers::SHIFT);
        window.key(Key::Home);
        assert_eq!(window.focus(), first);
        assert!(window.is_in_view(first));
    }

    /// Neither theme is at an end of its list, so the arrows have both ways to
    /// go.
    const CHOSEN: &str = "[theme]\ndark_name = \"nord\"\nlight_name = \"gruvbox-light\"\n";

    #[test]
    fn tab_enters_each_list_at_its_chosen_row_and_leaves_with_one_press() {
        let mut window = Window::open(CHOSEN);
        let auto = window.control("Auto (follow OS)");
        let dark = window.row(DARK, "Nord");
        let light = window.row(LIGHT, "Gruvbox Light");
        let rows = [window.rows(DARK), window.rows(LIGHT)].concat();

        window.tab_to(auto);
        for expected in [dark, light] {
            window.key(Key::Tab);
            assert_eq!(window.focus(), expected);
        }
        window.key(Key::Tab);
        assert!(!rows.contains(&window.focus()), "past the light list");

        for expected in [light, dark, auto] {
            window.key_with(Key::Tab, Modifiers::SHIFT);
            assert_eq!(window.focus(), expected);
        }
    }

    #[test]
    fn the_arrows_home_and_end_stop_at_the_ends_of_each_list() {
        let mut window = Window::open(CHOSEN);
        for (list, chosen) in [(DARK, "Nord"), (LIGHT, "Gruvbox Light")] {
            let rows = window.rows(list);
            let chosen = window.row(list, chosen);
            let at = rows.iter().position(|row| *row == chosen).expect("listed");
            window.focus_row(list, chosen);

            window.key(Key::ArrowDown);
            assert_eq!(window.focus(), rows[at + 1]);
            window.key(Key::ArrowUp);
            window.key(Key::ArrowUp);
            assert_eq!(window.focus(), rows[at - 1]);

            window.key(Key::End);
            assert_eq!(Some(&window.focus()), rows.last());
            for _ in 0..2 {
                window.key(Key::ArrowDown);
                assert_eq!(Some(&window.focus()), rows.last(), "list {list}");
            }
            window.key(Key::Home);
            assert_eq!(window.focus(), rows[0]);
            for _ in 0..2 {
                window.key(Key::ArrowUp);
                assert_eq!(window.focus(), rows[0], "list {list}");
            }
        }
        // None of that chose anything.
        assert!(!window.modal.has_unsaved_changes());
        assert!(window.is_selected(window.row(DARK, "Nord")));
        assert!(window.is_selected(window.row(LIGHT, "Gruvbox Light")));
    }

    #[test]
    fn an_arrow_in_the_frame_after_entering_moves_exactly_one_row() {
        const NONE: Modifiers = Modifiers::NONE;
        // Forwards into each list, then backwards into each.
        for (entry, list, presses) in [
            (NONE, DARK, 1),
            (NONE, LIGHT, 2),
            (Modifiers::SHIFT, LIGHT, 1),
            (Modifiers::SHIFT, DARK, 2),
        ] {
            for (arrow, step) in [(Key::ArrowDown, 1), (Key::ArrowUp, -1)] {
                let mut window = Window::open(CHOSEN);
                let rows = window.rows(list);
                let name = ["Nord", "Gruvbox Light"][list];
                let chosen = window.row(list, name);
                let at = rows.iter().position(|row| *row == chosen).expect("listed");
                // The control past the lists on the side entered from.
                let start = if entry == NONE {
                    window.control("Auto (follow OS)")
                } else {
                    window.focus_row(LIGHT, window.row(LIGHT, "Gruvbox Light"));
                    window.key(Key::Tab);
                    window.focus()
                };
                window.tab_to(start);
                for _ in 1..presses {
                    window.key_with(Key::Tab, entry);
                }

                window.press(&[(Key::Tab, entry)]);
                window.press(&[(arrow, NONE)]);
                window.settle();

                let expected = rows[at.checked_add_signed(step).expect("in the list")];
                assert_eq!(window.focus(), expected, "list {list} {entry:?} {arrow:?}");
            }
        }
    }

    #[test]
    fn an_arrow_right_after_entering_at_an_end_stays_in_the_list() {
        let first = themes::all_themes()[0];
        let toml = format!("[theme]\ndark_name = \"{}\"\n", first.slug);
        let mut window = Window::open(&toml);
        let row = window.row(DARK, &first.name);
        window.tab_to(window.control("Auto (follow OS)"));

        window.press(&[(Key::Tab, Modifiers::NONE)]);
        window.press(&[(Key::ArrowUp, Modifiers::NONE)]);
        window.settle();

        assert_eq!(window.focus(), row);
    }

    #[test]
    fn every_press_in_a_frame_and_every_repeat_moves_the_focus() {
        let mut window = Window::open("");
        let rows = window.rows(DARK);
        window.focus_row(DARK, rows[0]);

        window.press(&[(Key::ArrowDown, Modifiers::NONE); 3]);
        window.settle();
        assert_eq!(window.focus(), rows[3]);

        window.frame(vec![Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        }]);
        window.settle();
        assert_eq!(window.focus(), rows[4]);

        window.key_with(Key::ArrowDown, Modifiers::SHIFT);
        window.key_with(Key::Home, Modifiers::CTRL);
        assert_eq!(window.focus(), rows[4], "only unmodified keys move");
    }

    #[test]
    fn a_list_is_entered_at_its_chosen_row_again_after_it_is_left() {
        let mut window = Window::open(CHOSEN);
        let chosen = window.row(DARK, "Nord");
        window.focus_row(DARK, chosen);
        window.key(Key::Home);
        assert_ne!(window.focus(), chosen);

        window.key(Key::Tab);
        window.key_with(Key::Tab, Modifiers::SHIFT);
        assert_eq!(window.focus(), chosen);

        window.key(Key::Home);
        window.key_with(Key::Tab, Modifiers::SHIFT);
        window.key(Key::Tab);
        assert_eq!(window.focus(), chosen);
    }

    #[test]
    fn left_and_right_leave_the_focus_on_its_row() {
        let mut window = Window::open("");
        for list in [DARK, LIGHT] {
            let rows = window.rows(list);
            for at in [0, rows.len() / 2, rows.len() - 1] {
                window.focus_row(list, rows[at]);
                for key in [Key::ArrowLeft, Key::ArrowRight] {
                    window.key(key);
                    assert_eq!(window.focus(), rows[at], "list {list} row {at} {key:?}");
                }
            }
        }
    }

    #[test]
    fn a_tab_after_an_arrow_in_one_frame_still_leaves_the_list() {
        const NONE: Modifiers = Modifiers::NONE;
        let mut window = Window::open(CHOSEN);
        let auto = window.control("Auto (follow OS)");
        let dark = window.row(DARK, "Nord");
        let light = window.row(LIGHT, "Gruvbox Light");
        let rows = [window.rows(DARK), window.rows(LIGHT)].concat();

        for arrow in [Key::ArrowDown, Key::ArrowRight] {
            window.focus_row(DARK, dark);
            window.press(&[(arrow, NONE), (Key::Tab, NONE)]);
            window.settle();
            assert_eq!(window.focus(), light, "dark list forwards, {arrow:?}");

            window.press(&[(arrow, NONE), (Key::Tab, Modifiers::SHIFT)]);
            window.settle();
            assert_eq!(window.focus(), dark, "light list backwards, {arrow:?}");

            window.press(&[(arrow, NONE), (Key::Tab, Modifiers::SHIFT)]);
            window.settle();
            assert_eq!(window.focus(), auto, "dark list backwards, {arrow:?}");

            window.focus_row(LIGHT, light);
            window.press(&[(arrow, NONE), (Key::Tab, NONE)]);
            window.settle();
            assert!(!rows.contains(&window.focus()), "light forwards, {arrow:?}");
        }
    }

    #[test]
    fn a_click_on_another_row_takes_the_focus_of_a_focused_list() {
        let mut window = Window::open("");
        let dark = window.rows(DARK);
        window.focus_row(DARK, dark[0]);

        window.click(window.painted("Nord", DARK).place.center());

        assert_eq!(window.focus(), window.row(DARK, "Nord"));
        assert_eq!(window.theme().dark_name, "nord");
        window.key(Key::ArrowDown);
        let at = dark.iter().position(|row| *row == window.focus());
        assert_eq!(
            at,
            themes::all_themes()
                .iter()
                .position(|t| t.slug == "nord")
                .map(|i| i + 1)
        );
    }

    #[test]
    fn a_managed_config_cannot_be_changed_by_click_or_key() {
        let mut window =
            Window::open("managed_by = \"Home Manager\"\n[theme]\ndark_name = \"nord\"\n");
        let chosen = window.row(DARK, "Nord");
        let other = window.row(DARK, "Dracula");
        let light = window.row(LIGHT, "Nord");
        assert!(window.is_selected(chosen), "the theme in use still shows");
        assert!(window.shows(SCROLL_HINT));

        window.click(window.painted("Dracula", DARK).place.center());
        window.click(window.painted("Nord", LIGHT).place.center());
        window.click(window.painted("Light", 0).place.center());
        for _ in 0..40 {
            window.key(Key::Tab);
            assert!(![chosen, other, light].contains(&window.focus()));
            window.key(Key::Enter);
            window.key(Key::Space);
        }

        assert_eq!(window.theme().dark_name, "nord");
        assert_eq!(window.theme().light_name, "catppuccin-latte");
        assert_eq!(window.theme().mode, ThemeMode::Dark);
    }

    #[test]
    fn a_managed_config_scrolls_by_page_keys() {
        let mut window = Window::open("managed_by = \"Home Manager\"\n");
        let last = window.row(LIGHT, last_theme());
        window.size = SHORT;
        window.settle();
        assert!(!window.is_in_view(last), "setup: the window is too short");

        for _ in 0..30 {
            window.key(Key::PageDown);
        }
        assert!(window.is_in_view(last));
        assert!(!window.shows("Theme Mode:"));

        for _ in 0..30 {
            window.key(Key::PageUp);
        }
        assert!(window.shows("Theme Mode:"));
        assert!(!window.is_in_view(last));
    }

    #[test]
    fn an_editable_tab_has_no_scroll_hint() {
        assert!(!Window::open("").shows(SCROLL_HINT));
    }

    #[test]
    fn the_colour_sample_sits_between_its_label_and_its_list() {
        for (mode, label, list) in [
            ("dark", "Dark Theme:", DARK),
            ("auto", "Dark Theme:", DARK),
            ("light", "Light Theme:", LIGHT),
        ] {
            let window = Window::open(&format!("[theme]\nmode = \"{mode}\"\n"));
            let top = |text, nth| window.painted(text, nth).place.top();
            let sample = top("ANSI Colors:", 0);
            assert!(top(label, 0) < sample, "{mode}");
            assert!(sample < top(&themes::all_themes()[0].name, list), "{mode}");
            let samples = window.painted.iter().filter(|p| p.text == "ANSI Colors:");
            assert_eq!(samples.count(), 1, "{mode}");
        }
    }

    const LEGACY: &str = "[theme]\nname = \"gruvbox-dark\"\n";

    #[test]
    fn the_legacy_theme_name_shows_as_the_dark_theme_in_use() {
        let window = Window::open(LEGACY);

        assert!(window.is_selected(window.row(DARK, "Gruvbox Dark")));
        assert!(!window.is_selected(window.row(DARK, "Catppuccin Mocha")));
        let gruvbox = themes::by_slug("gruvbox-dark").expect("a built-in theme");
        assert!(window.fills.contains(&color(gruvbox.cursor)));
        assert!(
            !window
                .fills
                .contains(&color(themes::CATPPUCCIN_MOCHA.cursor))
        );
        // Looking at the tab is not an edit.
        assert!(!window.modal.has_unsaved_changes());
        assert_eq!(window.theme().name.as_deref(), Some("gruvbox-dark"));
    }

    #[test]
    fn the_default_dark_theme_can_be_chosen_over_the_legacy_name() {
        let mut window = Window::open(LEGACY);
        let mocha = window.row(DARK, "Catppuccin Mocha");

        window.click(window.painted("Catppuccin Mocha", DARK).place.center());

        assert_eq!(
            window.theme().active_slug(ColorScheme::Dark),
            "catppuccin-mocha"
        );
        assert!(window.is_selected(mocha));
    }

    #[test]
    fn choosing_a_light_theme_leaves_the_legacy_name_alone() {
        let mut window = Window::open(LEGACY);

        window.click(window.painted("Nord", LIGHT).place.center());

        assert_eq!(window.theme().light_name, "nord");
        assert_eq!(window.theme().name.as_deref(), Some("gruvbox-dark"));
        assert_eq!(window.theme().dark_name, "catppuccin-mocha");
    }

    /// A custom theme whose colours are all `level`, but for its background.
    fn custom_table(name: &str, background: &str) -> String {
        let ansi = ["\"#808080\""; 16].join(", ");
        format!(
            "[custom_themes.\"{name}\"]\nforeground = \"#e0e0e0\"\n\
             background = \"{background}\"\nansi = [{ansi}]\n"
        )
    }

    /// Three custom themes: one with the display name of a built-in theme, one
    /// with a built-in theme's slug and one with a name of its own.
    fn custom_themes_toml() -> String {
        [
            custom_table("mine", "#123456"),
            custom_table("dracula", "#201020"),
            custom_table("Nord", "#102010"),
        ]
        .concat()
    }

    const CUSTOM_LABELS: [&str; 3] = [
        "Nord (custom)",
        "dracula (custom, replaces the built-in)",
        "mine (custom)",
    ];

    fn labels() -> Vec<String> {
        CUSTOM_LABELS
            .into_iter()
            .map(str::to_owned)
            .chain(
                themes::all_themes()
                    .iter()
                    .filter(|theme| theme.slug != "dracula")
                    .map(|theme| theme.name.to_string()),
            )
            .collect()
    }

    fn label_of(window: &Window, row: NodeId) -> &str {
        window.node(row).label().expect("a named row")
    }

    #[test]
    fn custom_themes_come_first_by_name_and_one_replaces_its_built_in() {
        let window = Window::open(&custom_themes_toml());

        for (list, suffix) in [(DARK, ", dark theme"), (LIGHT, ", light theme")] {
            let rows: Vec<NodeId> = labels()
                .iter()
                .map(|label| window.control(&format!("{label}{suffix}")))
                .collect();
            let tops: Vec<f32> = rows.iter().map(|&row| window.bounds(row).top()).collect();
            assert!(tops.is_sorted(), "{tops:?}");
            for label in labels() {
                assert!(window.painted(&label, list).place.is_positive(), "{label}");
            }
        }
        assert!(!window.shows("Dracula"));
    }

    #[test]
    fn a_custom_theme_is_chosen_by_keys_and_saved() {
        let mut window = Window::open(&custom_themes_toml());
        let mine = window.control("mine (custom), dark theme");
        let first = window.control("Nord (custom), dark theme");

        window.enter_dark_list_at_the_top(first);
        window.key(Key::ArrowDown);
        window.key(Key::ArrowDown);
        assert_eq!(window.focus(), mine);
        window.frame_after(1.0, Vec::new());
        assert_eq!(window.previewed(), Some(pointed("mine")));
        window.key(Key::Enter);

        assert_eq!(window.theme().dark_name, "mine");
        assert!(window.is_selected(mine));
        window.activate("Apply");
        assert!(
            window.saved().contains("dark_name = \"mine\""),
            "{}",
            window.saved()
        );
    }

    #[test]
    fn each_list_stays_one_tab_stop_with_custom_rows() {
        let mut window = Window::open(&custom_themes_toml());
        window.enter_dark_list_at_the_top(window.control("Nord (custom), dark theme"));

        window.key(Key::Tab);

        let focused = label_of(&window, window.focus()).to_owned();
        assert!(focused.ends_with(", light theme"), "{focused}");
    }

    #[test]
    fn pointing_at_a_custom_row_previews_its_palette() {
        let mut window = Window::open(&custom_themes_toml());

        window.hover_row(LIGHT, "dracula (custom, replaces the built-in)");

        let (preview, _) = window.preview().expect("a preview");
        assert_eq!(shown(preview), pointed("dracula"));
        assert_eq!(
            preview.theme.palette(ColorScheme::Light).background,
            (0x20, 0x10, 0x20)
        );
    }

    #[test]
    fn a_configured_custom_theme_is_the_selected_row_and_sample() {
        let toml = format!("[theme]\ndark_name = \"mine\"\n{}", custom_themes_toml());
        let window = Window::open(&toml);

        assert!(window.is_selected(window.control("mine (custom), dark theme")));
        assert!(window.fills.contains(&color((0x12, 0x34, 0x56))));
    }

    #[test]
    fn a_long_name_or_one_with_control_characters_keeps_a_row_one_line() {
        let long = "x".repeat(200);
        let toml = [
            custom_table(&long, "#123456"),
            custom_table("a\\nb", "#201020"),
            custom_table("c\\td", "#102010"),
        ]
        .concat();
        let window = Window::open(&toml);
        let plain = window.control("Nord, dark theme");
        let height = window.bounds(plain).height();
        let line = window.painted("Nord", DARK).place.height();

        for name in [long.as_str(), "a\nb", "c\td"] {
            let label = format!("{name} (custom)");
            for (list, suffix) in [(DARK, ", dark theme"), (LIGHT, ", light theme")] {
                let row = window.control(&format!("{label}{suffix}"));
                let bounds = window.bounds(row);
                assert!((bounds.height() - height).abs() < 0.5, "{name:?}");
                assert!(bounds.right() <= window.size.x, "{name:?}");
                let painted = window.painted(&label, list);
                assert!(painted.place.height() < 1.5 * line, "{name:?}");
                assert!(painted.place.right() <= bounds.right(), "{name:?}");
            }
        }
    }

    // ── Rows that change under the focus ─────────────────────────────

    /// A config with a grey custom theme of each name, over `toml`.
    fn with_themes(window: &Window, names: &[&str]) -> Config {
        let grey = freminal_common::custom_theme::ThemeColor::new(9, 9, 9);
        let mut config = window.modal.applied_config().clone();
        config.custom_themes = freminal_common::custom_theme::CustomThemesConfig::default();
        for name in names {
            config.custom_themes.set(
                (*name).to_owned(),
                freminal_common::custom_theme::CustomTheme {
                    foreground: grey,
                    background: grey,
                    ansi: [grey; 16],
                    cursor: None,
                    cursor_text: None,
                    selection_bg: None,
                    selection_fg: None,
                },
            );
        }
        config
    }

    fn focus_named(window: &mut Window, name: &str) {
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: window.control(name),
            data: None,
        };
        window.frame(vec![Event::AccessKitActionRequest(request)]);
        window.settle();
        assert_eq!(focused_name(window), name);
    }

    fn focused_name(window: &Window) -> String {
        window
            .node(window.focus())
            .label()
            .unwrap_or_default()
            .to_owned()
    }

    fn enter() -> Event {
        Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    const MACCHIATO: &str = "Catppuccin Macchiato, dark theme";

    #[test]
    fn the_focus_stays_with_its_theme_when_the_list_grows_and_shrinks() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);

        for names in [&["a", "b", "c"][..], &["b"], &[]] {
            let config = with_themes(&window, names);
            window.modal.sync_from_config(&config);
            window.settle();

            assert_eq!(focused_name(&window), MACCHIATO, "{names:?}");
            assert_eq!(window.modal.theme_pointed(), None, "{names:?}");
        }
        window.key(Key::Enter);
        assert_eq!(window.theme().dark_name, "catppuccin-macchiato");
    }

    #[test]
    fn enter_in_the_frame_of_a_reload_chooses_the_theme_that_showed_the_focus() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);
        let config = with_themes(&window, &["a", "b", "c"]);

        window.modal.sync_from_config(&config);
        window.frame(vec![enter()]);
        window.settle();

        assert_eq!(window.theme().dark_name, "catppuccin-macchiato");
    }

    #[test]
    fn a_built_in_theme_replaced_by_a_custom_one_keeps_the_focus() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);
        let config = with_themes(&window, &["a", "catppuccin-macchiato"]);

        window.modal.sync_from_config(&config);
        window.settle();

        assert_eq!(
            focused_name(&window),
            "catppuccin-macchiato (custom, replaces the built-in), dark theme"
        );
    }

    #[test]
    fn a_focused_theme_that_is_gone_leaves_the_focus_on_the_chosen_one() {
        let mut window = Window::open("");
        let config = with_themes(&window, &["a", "b"]);
        window.modal.sync_from_config(&config);
        window.settle();

        for frame in [Vec::new(), vec![enter()]] {
            focus_named(&mut window, "a (custom), dark theme");
            let without = with_themes(&window, &["b"]);

            window.modal.sync_from_config(&without);
            window.frame(frame);
            window.settle();

            assert_eq!(focused_name(&window), "Catppuccin Mocha, dark theme");
            assert_eq!(window.theme().dark_name, DEFAULT);
            assert_eq!(window.modal.theme_pointed(), None);
            window.modal.sync_from_config(&config);
            window.settle();
        }
    }

    // ── A preview that ends stays ended ──────────────────────────────

    /// Press the focused control as a held key does, at each gap, and count
    /// what is pointed at from one preview to the next.
    fn pointed_while_holding(window: &mut Window, gap: f64) -> Vec<Option<String>> {
        let mut changes = vec![window.modal.theme_pointed().map(str::to_owned)];
        for _ in 0..8 {
            window.frame_after(gap, vec![enter()]);
            window.settle();
            changes.push(window.modal.theme_pointed().map(str::to_owned));
        }
        changes.dedup();
        changes
    }

    #[test]
    fn rows_moved_under_a_resting_pointer_end_the_preview_once() {
        for gap in [0.05, 0.22, 0.5] {
            let mut window = Window::open("");
            focus_named(&mut window, "Copy the dark theme");
            window.hover_row(DARK, "Nord");
            assert_eq!(window.previewed(), Some(pointed("nord")));

            // Each press adds a theme above the rows, which move down.
            let changes = pointed_while_holding(&mut window, gap);

            assert_eq!(changes, [Some("nord".to_owned()), None], "{gap}");
            assert!(!window.modal.applied_config().custom_themes.is_empty());
        }
    }

    #[test]
    fn a_mode_chosen_by_assistive_technology_ends_the_preview_until_pointed_again() {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");

        window.activate("Light");

        assert_eq!(window.modal.theme_pointed(), None);
        nudge(&mut window, DARK, "Nord");
        assert_eq!(window.previewed(), Some(pointed("nord")));
    }

    #[test]
    fn a_theme_chosen_while_another_is_pointed_at_ends_the_preview() {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");

        window.activate("Dracula, dark theme");

        assert_eq!(window.theme().dark_name, "dracula");
        assert_eq!(window.modal.theme_pointed(), None);
    }

    // ── Behind the close prompt ──────────────────────────────────────

    #[test]
    fn the_lists_take_nothing_while_the_close_prompt_asks() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);
        window.key(Key::Enter);
        // Not the chosen row, so that Enter or Space getting through shows.
        focus_named(&mut window, "Nord, dark theme");
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        assert!(window.is_asking());
        let row = window.focus();

        for key in [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::Home,
            Key::End,
            Key::Enter,
            Key::Space,
            Key::PageDown,
        ] {
            window.key(key);
            assert_eq!(window.focus(), row, "{key:?}");
        }
        window.press(&[
            (Key::ArrowDown, Modifiers::NONE),
            (Key::Enter, Modifiers::NONE),
        ]);
        window.settle();
        window.click(window.painted("Nord", DARK).place.center());
        window.activate("Dracula, dark theme");

        assert_eq!(window.theme().dark_name, "catppuccin-macchiato");
        assert_eq!(window.focus(), row);
        assert!(window.is_asking());

        window.answer("Cancel");
        assert!(!window.is_asking(), "the prompt is gone");
        focus_named(&mut window, MACCHIATO);
        window.key(Key::ArrowDown);
        window.key(Key::Enter);
        assert_ne!(window.theme().dark_name, "catppuccin-macchiato");
    }

    // ── How soon the next preview may come ───────────────────────────

    /// Move the pointer onto a row, in one frame.
    fn move_onto(window: &mut Window, theme: &str) {
        let row = window.row(DARK, theme);
        let at = window.bounds(row).center();
        window.frame(vec![Event::PointerMoved(at)]);
    }

    /// A window previewing Nord, long after anything else changed.
    fn previewing_nord() -> Window {
        let mut window = Window::open("");
        window.hover_row(DARK, "Nord");
        window.frame_after(1.0, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("nord"));
        window
    }

    #[test]
    fn a_preview_takes_the_place_of_another_half_a_second_later_at_the_soonest() {
        let mut window = previewing_nord();
        move_onto(&mut window, "Dracula");
        window.frame_after(0.21, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "settled");

        move_onto(&mut window, "Nord");
        window.frame_after(0.3, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "too soon");
        // Past the frames egui asks for after any input.
        window.frame_after(0.001, Vec::new());
        window.frame_after(0.001, Vec::new());
        assert!(
            window.repaint > Duration::ZERO && window.repaint <= Duration::from_millis(200),
            "a frame is asked for when it is due: {:?}",
            window.repaint
        );

        window.frame_after(0.13, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "450 ms");

        window.frame_after(0.07, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("nord"));
    }

    #[test]
    fn a_preview_ends_without_waiting_and_the_next_one_waits() {
        let mut window = previewing_nord();
        move_onto(&mut window, "Dracula");
        window.frame_after(0.21, Vec::new());

        let off = window.painted("Theme Mode:", 0).place.center();
        window.frame(vec![Event::PointerMoved(off)]);
        window.frame_after(0.21, Vec::new());
        assert_eq!(window.modal.theme_pointed(), None, "ended");

        move_onto(&mut window, "Nord");
        window.frame_after(0.3, Vec::new());
        assert_eq!(window.modal.theme_pointed(), None, "too soon");
        window.frame_after(0.2, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("nord"));
    }

    #[test]
    fn a_choice_is_shown_at_once_however_lately_the_preview_changed() {
        let mut window = previewing_nord();
        move_onto(&mut window, "Dracula");
        window.frame_after(0.21, Vec::new());
        move_onto(&mut window, "Nord");

        window.activate("Gruvbox Dark, dark theme");

        assert_eq!(window.theme().dark_name, "gruvbox-dark");
        assert_eq!(
            window.previewed().map(|(name, _)| name),
            Some("gruvbox-dark")
        );
    }

    #[test]
    fn leaving_the_tab_does_not_forget_when_the_preview_changed() {
        let mut window = previewing_nord();
        window.activate("Font");
        window.activate("Theme");

        move_onto(&mut window, "Dracula");
        window.frame_after(0.21, Vec::new());
        assert_eq!(window.modal.theme_pointed(), None, "too soon");

        window.frame_after(0.3, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("dracula"));
    }

    // ── A scroll hands over to the row it brings ─────────────────────

    fn wheel(phase: egui::TouchPhase, points: f32) -> Event {
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            source: egui::MouseWheelSource::Wheel,
            delta: egui::vec2(0.0, -points),
            phase,
            modifiers: Modifiers::NONE,
        }
    }

    /// A short window previewing Dracula, under the pointer.
    fn short_over_dracula() -> Window {
        let mut window = Window::open("");
        window.size = SHORT;
        window.settle();
        window.hover_row(DARK, "Dracula");
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "setup");
        window
    }

    #[test]
    fn a_row_brought_under_the_pointer_by_one_scroll_or_a_swipe_is_previewed() {
        use egui::TouchPhase::{End, Move, Start};

        for points in [30.0_f32, 45.0, 60.0, 90.0, 120.0] {
            for swipe in [false, true] {
                let mut window = short_over_dracula();
                if swipe {
                    window.frame(vec![wheel(Start, 0.0)]);
                    window.frame(vec![wheel(Move, points)]);
                    for _ in 0..4 {
                        window.frame(vec![wheel(Move, 6.0)]);
                    }
                    window.frame(vec![wheel(End, 0.0)]);
                } else {
                    window.frame(vec![wheel(Move, points)]);
                }
                window.settle();

                let pointed = window.modal.theme_pointed();

                assert!(
                    pointed.is_some_and(|theme| theme != "dracula"),
                    "{points} points, swipe {swipe}: {pointed:?}"
                );
            }
        }
    }

    // ── Keys the close prompt and the mode take ──────────────────────

    #[test]
    fn enter_and_space_behind_the_close_prompt_choose_nothing_for_the_focused_row() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);
        window.key(Key::Enter);
        focus_named(&mut window, "Nord, dark theme");
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        assert!(window.is_asking());

        for key in [Key::Enter, Key::Space] {
            window.key(key);
            assert_eq!(window.theme().dark_name, "catppuccin-macchiato", "{key:?}");
        }
    }

    #[test]
    fn a_mode_chosen_while_the_keyboard_points_ends_the_preview() {
        let mut window = Window::open("");
        focus_named(&mut window, MACCHIATO);
        window.key(Key::ArrowDown);
        assert_eq!(
            window.modal.theme_pointed(),
            Some("catppuccin-mocha"),
            "setup"
        );

        window.activate("Light");

        assert_eq!(window.modal.theme_pointed(), None);
    }

    #[test]
    fn choosing_the_chosen_theme_again_does_not_skip_the_wait() {
        let mut window = Window::open("");
        // A light theme while the mode is dark: only a preview shows it.
        focus_named(&mut window, "Solarized Light, light theme");
        window.key(Key::Enter);
        assert_eq!(window.theme().light_name, "solarized-light");
        assert_eq!(window.modal.theme_pointed(), Some("solarized-light"));
        let reloaded = window.modal.applied_config().clone();
        window.modal.sync_from_config(&reloaded);
        window.frame(Vec::new());

        window.frame(vec![enter()]);
        assert_eq!(window.modal.theme_pointed(), None, "too soon");

        window.settle();
        assert_eq!(window.modal.theme_pointed(), Some("solarized-light"));
    }

    // ── A new window ─────────────────────────────────────────────────

    /// Close Settings and open it again in a new window, whose clock starts at
    /// 0, or in the same one.
    fn reopen(window: &mut Window, new_window: bool, tab: Option<SettingsTab>) {
        assert!(window.modal.request_close(), "nothing to ask about");
        let config = window.modal.applied_config().clone();
        if new_window {
            window.ctx = egui::Context::default();
            window.ctx.enable_accesskit();
            window.clock = 0.0;
        }
        match tab {
            Some(tab) => window.modal.open_to_tab(&config, Vec::new(), tab),
            None => window.modal.open(&config, Vec::new()),
        }
        window.frame_after(0.0, Vec::new());
    }

    /// The seconds after reopening until Dracula, pointed at from the first
    /// frame on the Theme tab, is previewed.
    fn seconds_until_dracula(window: &mut Window) -> f64 {
        let opened = window.clock;
        window.frame_after(0.001, Vec::new());
        // A new window takes the pointer's arrival for no movement.
        let at = window.bounds(window.row(DARK, "Dracula")).center();
        for at in [at - egui::vec2(1.0, 0.0), at] {
            window.frame_after(0.001, vec![Event::PointerMoved(at)]);
        }
        while window.modal.theme_pointed() != Some("dracula") {
            window.frame_after(0.01, Vec::new());
            assert!(window.clock - opened < 2.0, "never previewed");
        }
        window.clock - opened
    }

    #[test]
    fn a_new_session_waits_from_its_first_frame_on_its_own_clock() {
        for new_window in [true, false] {
            for tab in [Some(SettingsTab::Theme), None] {
                // Closed with a preview up or already ended, which leaves a
                // time of the old clock behind, and at once or much later.
                for (ended, after) in [(false, 30.0), (true, 0.0)] {
                    let mut window = Window::open("");
                    window.frame_after(600.0, Vec::new());
                    window.hover_row(DARK, "Nord");
                    if ended {
                        window.leave();
                    }
                    window.frame_after(after, Vec::new());

                    reopen(&mut window, new_window, tab);
                    if tab.is_none() {
                        // Opened on another tab, whose first frame counts.
                        window.activate("Theme");
                    }
                    let waited = seconds_until_dracula(&mut window);

                    let what =
                        format!("new window {new_window}, {tab:?}, ended {ended}, after {after}");
                    assert!(waited < 0.7, "{what}: {waited}");
                    if tab.is_some() {
                        assert!(waited >= 0.5, "{what}: {waited}");
                    }
                }
            }
        }
    }

    // ── A move the end of a list stops ───────────────────────────────

    /// A window where the focus is on the first or last row of `list` and the
    /// pointer, moved since, previews another row.
    fn pointing_away_from_the_end(list: usize, end: Key) -> (Window, String) {
        let mut window = Window::open("");
        let themes = themes::all_themes();
        let at = if end == Key::Home {
            0
        } else {
            themes.len() - 1
        };
        let row = window.rows(list)[at];
        request(&mut window, egui::accesskit::Action::Focus, row);
        window.settle();
        assert_eq!(window.focus(), row, "setup");
        point_at_dracula(&mut window, list);
        (window, themes[at].slug.to_string())
    }

    fn point_at_dracula(window: &mut Window, list: usize) {
        window.hover_row(list, "Dracula");
        window.frame_after(1.0, Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "setup");
    }

    #[test]
    fn a_move_stopped_at_the_end_of_a_list_takes_the_preview_from_the_pointer() {
        for list in [DARK, LIGHT] {
            for (end, keys) in [
                (
                    Key::Home,
                    [Key::ArrowUp, Key::Home, Key::ArrowLeft, Key::ArrowRight],
                ),
                (
                    Key::End,
                    [Key::ArrowDown, Key::End, Key::ArrowLeft, Key::ArrowRight],
                ),
            ] {
                let (mut window, focused) = pointing_away_from_the_end(list, end);
                let row = window.focus();
                for key in keys {
                    point_at_dracula(&mut window, list);

                    window.key(key);

                    assert_eq!(window.focus(), row, "{list} {key:?}");
                    assert_eq!(
                        window.modal.theme_pointed(),
                        Some(focused.as_str()),
                        "{list} {key:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn asking_for_the_focus_a_row_has_takes_the_preview_from_the_pointer() {
        let (mut window, focused) = pointing_away_from_the_end(DARK, Key::End);
        let row = window.focus();

        request(&mut window, egui::accesskit::Action::Focus, row);
        window.settle();

        assert_eq!(window.modal.theme_pointed(), Some(focused.as_str()));
    }

    #[test]
    fn the_pointer_wins_over_a_stopped_move_in_the_same_frame() {
        let (mut window, _) = pointing_away_from_the_end(DARK, Key::End);
        let row = window.row(DARK, "Nord");
        let at = window.bounds(row).center();

        window.frame(vec![
            Event::PointerMoved(at),
            Event::Key {
                key: Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ]);
        window.settle();

        assert_eq!(window.modal.theme_pointed(), Some("nord"));
    }

    #[test]
    fn a_stopped_move_after_a_tab_or_behind_the_prompt_counts_for_nothing() {
        let (mut window, _) = pointing_away_from_the_end(LIGHT, Key::End);
        // The Tab leaves the last list, so the arrow is not for it.
        window.press(&[(Key::Tab, Modifiers::NONE), (Key::End, Modifiers::NONE)]);
        assert_ne!(window.modal.theme_pointed(), Some("zenburn"));

        let (mut window, focused) = pointing_away_from_the_end(DARK, Key::End);
        let row = window.focus();
        window.press(&[
            (Key::Tab, Modifiers::SHIFT),
            (Key::ArrowDown, Modifiers::NONE),
        ]);
        assert_ne!(window.modal.theme_pointed(), Some(focused.as_str()));

        let (mut window, _) = pointing_away_from_the_end(DARK, Key::End);
        focus_named(&mut window, MACCHIATO);
        window.key(Key::Enter);
        window.key(Key::End);
        window.hover_row(DARK, "Dracula");
        window.frame_after(1.0, Vec::new());
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        for key in [Key::ArrowDown, Key::End] {
            window.key(key);
            assert_eq!(window.modal.theme_pointed(), Some("dracula"), "{key:?}");
        }
        request(&mut window, egui::accesskit::Action::Focus, row);
        window.settle();
        assert_eq!(window.modal.theme_pointed(), Some("dracula"), "request");
    }

    #[test]
    fn the_pointer_takes_the_preview_back_by_a_click_or_a_wheel_that_moves_nothing() {
        let (mut window, focused) = pointing_away_from_the_end(DARK, Key::End);
        let row = window.row(DARK, "Dracula");
        let at = window.bounds(row).center();
        window.key(Key::End);
        assert_eq!(
            window.modal.theme_pointed(),
            Some(focused.as_str()),
            "setup"
        );

        // A click on the row the pointer is already on, with no movement.
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        window.frame(vec![button(true)]);
        window.frame(vec![button(false)]);
        window.frame_after(1.0, Vec::new());
        window.settle();
        assert_eq!(window.modal.theme_pointed(), Some("dracula"));

        // A wheel at the top of the window, which cannot scroll further up.
        let mut window = Window::open("");
        let first = window.rows(DARK)[0];
        window.size = SHORT;
        window.settle();
        window.hover_row(DARK, "Dracula");
        request(&mut window, egui::accesskit::Action::Focus, first);
        window.key(Key::Home);
        window.frame_after(1.0, Vec::new());
        let before = window.bounds(first);
        assert_ne!(window.modal.theme_pointed(), Some("dracula"), "setup");

        window.frame(vec![wheel(egui::TouchPhase::Move, -40.0)]);
        window.settle();

        assert_eq!(window.bounds(first), before, "setup: nothing scrolled");
        assert_eq!(window.modal.theme_pointed(), Some("dracula"));
    }
}
