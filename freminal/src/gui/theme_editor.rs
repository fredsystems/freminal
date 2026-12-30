// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the custom theme editor does to the drafted config: the text of its
//! boxes, the hue, saturation and value of each colour, and copying, renaming
//! and deleting themes. Nothing here draws.
//!
//! Every change goes to the draft at once, except text that cannot be used.
//! Such text stays in its box, the draft keeps the last value that could be
//! used, and the config must not be saved until the box is put right.

use std::collections::BTreeMap;

use conv2::ConvUtil;
use freminal_common::config::ThemeConfig;
use freminal_common::custom_theme::{
    CustomTheme, CustomThemesConfig, ThemeColor, check_name_is_not_built_in,
};
use freminal_common::preset::PresetsConfig;
use freminal_common::themes::{self, ThemePalette};

/// The parts of the drafted config that name themes.
pub(super) struct ThemeDraft<'a> {
    pub(super) custom_themes: &'a mut CustomThemesConfig,
    pub(super) theme: &'a mut ThemeConfig,
    pub(super) presets: &'a mut PresetsConfig,
}

/// How bright an ANSI colour is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum AnsiIntensity {
    Normal,
    Bright,
}

/// The eight ANSI colours, in the order a theme lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum AnsiColor {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
}

/// One of the colours of a theme that can be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ColorSlot {
    Foreground,
    Background,
    Cursor,
    CursorText,
    SelectionBackground,
    SelectionText,
    Ansi(AnsiIntensity, AnsiColor),
}

/// Where the colour of a slot comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorSource {
    /// Every theme holds it.
    Required,
    /// Left out of the theme, and derived from its other colours.
    Automatic,
    /// Written in the theme, though it could be left out.
    Manual,
}

const fn ansi_index(intensity: AnsiIntensity, color: AnsiColor) -> usize {
    let base = match intensity {
        AnsiIntensity::Normal => 0,
        AnsiIntensity::Bright => 8,
    };
    base + match color {
        AnsiColor::Black => 0,
        AnsiColor::Red => 1,
        AnsiColor::Green => 2,
        AnsiColor::Yellow => 3,
        AnsiColor::Blue => 4,
        AnsiColor::Magenta => 5,
        AnsiColor::Cyan => 6,
        AnsiColor::White => 7,
    }
}

impl ColorSlot {
    /// Every slot, in the order an editor lists them.
    pub(super) const ALL: [Self; 22] = {
        use AnsiColor::{Black, Blue, Cyan, Green, Magenta, Red, White, Yellow};
        use AnsiIntensity::{Bright, Normal};
        [
            Self::Foreground,
            Self::Background,
            Self::Cursor,
            Self::CursorText,
            Self::SelectionBackground,
            Self::SelectionText,
            Self::Ansi(Normal, Black),
            Self::Ansi(Normal, Red),
            Self::Ansi(Normal, Green),
            Self::Ansi(Normal, Yellow),
            Self::Ansi(Normal, Blue),
            Self::Ansi(Normal, Magenta),
            Self::Ansi(Normal, Cyan),
            Self::Ansi(Normal, White),
            Self::Ansi(Bright, Black),
            Self::Ansi(Bright, Red),
            Self::Ansi(Bright, Green),
            Self::Ansi(Bright, Yellow),
            Self::Ansi(Bright, Blue),
            Self::Ansi(Bright, Magenta),
            Self::Ansi(Bright, Cyan),
            Self::Ansi(Bright, White),
        ]
    };

    /// What the slot is called on screen.
    pub(super) const fn display_name(self) -> &'static str {
        use AnsiColor::{Black, Blue, Cyan, Green, Magenta, Red, White, Yellow};
        use AnsiIntensity::{Bright, Normal};
        match self {
            Self::Foreground => "Text",
            Self::Background => "Background",
            Self::Cursor => "Cursor",
            Self::CursorText => "Text under cursor",
            Self::SelectionBackground => "Selection background",
            Self::SelectionText => "Selected text",
            Self::Ansi(Normal, Black) => "Black",
            Self::Ansi(Normal, Red) => "Red",
            Self::Ansi(Normal, Green) => "Green",
            Self::Ansi(Normal, Yellow) => "Yellow",
            Self::Ansi(Normal, Blue) => "Blue",
            Self::Ansi(Normal, Magenta) => "Magenta",
            Self::Ansi(Normal, Cyan) => "Cyan",
            Self::Ansi(Normal, White) => "White",
            Self::Ansi(Bright, Black) => "Bright black",
            Self::Ansi(Bright, Red) => "Bright red",
            Self::Ansi(Bright, Green) => "Bright green",
            Self::Ansi(Bright, Yellow) => "Bright yellow",
            Self::Ansi(Bright, Blue) => "Bright blue",
            Self::Ansi(Bright, Magenta) => "Bright magenta",
            Self::Ansi(Bright, Cyan) => "Bright cyan",
            Self::Ansi(Bright, White) => "Bright white",
        }
    }

    /// The slot's colour in `palette`, the resolved form of a theme, so that
    /// a colour left out of the theme is the one derived for it.
    pub(super) const fn color(self, palette: &ThemePalette) -> ThemeColor {
        let (red, green, blue) = match self {
            Self::Foreground => palette.foreground,
            Self::Background => palette.background,
            Self::Cursor => palette.cursor,
            Self::CursorText => palette.cursor_text,
            Self::SelectionBackground => palette.selection_bg,
            Self::SelectionText => palette.selection_fg,
            Self::Ansi(intensity, color) => palette.ansi[ansi_index(intensity, color)],
        };
        ThemeColor::new(red, green, blue)
    }

    /// Where the slot's colour comes from in `theme`.
    pub(super) const fn source(self, theme: &CustomTheme) -> ColorSource {
        let optional = match self {
            Self::Cursor => theme.cursor,
            Self::CursorText => theme.cursor_text,
            Self::SelectionBackground => theme.selection_bg,
            Self::SelectionText => theme.selection_fg,
            Self::Foreground | Self::Background | Self::Ansi(..) => return ColorSource::Required,
        };
        if optional.is_some() {
            ColorSource::Manual
        } else {
            ColorSource::Automatic
        }
    }

    /// Write `color` in the slot of `theme`.
    const fn write(self, theme: &mut CustomTheme, color: ThemeColor) {
        match self {
            Self::Foreground => theme.foreground = color,
            Self::Background => theme.background = color,
            Self::Cursor => theme.cursor = Some(color),
            Self::CursorText => theme.cursor_text = Some(color),
            Self::SelectionBackground => theme.selection_bg = Some(color),
            Self::SelectionText => theme.selection_fg = Some(color),
            Self::Ansi(intensity, ansi) => theme.ansi[ansi_index(intensity, ansi)] = color,
        }
    }

    /// Leave the slot out of `theme`. A required slot is left as it is.
    const fn leave_out(self, theme: &mut CustomTheme) {
        match self {
            Self::Cursor => theme.cursor = None,
            Self::CursorText => theme.cursor_text = None,
            Self::SelectionBackground => theme.selection_bg = None,
            Self::SelectionText => theme.selection_fg = None,
            Self::Foreground | Self::Background | Self::Ansi(..) => {}
        }
    }
}

/// `value` within `0..=max`, and 0 where it is no number.
const fn bounded(value: f32, max: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, max)
    }
}

/// A hue, in degrees from 0 to 360.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(super) struct Hue(f32);

/// A saturation, from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(super) struct Saturation(f32);

/// The value (brightness) of a colour, from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(super) struct Brightness(f32);

impl Hue {
    pub(super) const MAX: f32 = 360.0;

    pub(super) const fn new(degrees: f32) -> Self {
        Self(bounded(degrees, Self::MAX))
    }

    pub(super) const fn get(self) -> f32 {
        self.0
    }
}

impl Saturation {
    pub(super) const MAX: f32 = 100.0;

    pub(super) const fn new(percent: f32) -> Self {
        Self(bounded(percent, Self::MAX))
    }

    pub(super) const fn get(self) -> f32 {
        self.0
    }
}

impl Brightness {
    pub(super) const MAX: f32 = 100.0;

    pub(super) const fn new(percent: f32) -> Self {
        Self(bounded(percent, Self::MAX))
    }

    pub(super) const fn get(self) -> f32 {
        self.0
    }
}

/// A colour as hue, saturation and value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hsv {
    pub(super) hue: Hue,
    pub(super) saturation: Saturation,
    pub(super) value: Brightness,
}

/// A channel from 0.0 to 1.0 as a byte, to the nearest one.
fn byte(channel: f32) -> u8 {
    // The clamp keeps the conversion in range.
    (channel * 255.0)
        .round()
        .clamp(0.0, 255.0)
        .approx_as::<u8>()
        .unwrap_or(u8::MAX)
}

impl Hsv {
    /// The hue of a grey and the saturation of black are not in the colour;
    /// both come out as 0.
    pub(super) fn of(color: ThemeColor) -> Self {
        let (red, green, blue) = color.rgb();
        let max_byte = red.max(green).max(blue);
        let spread_byte = max_byte - red.min(green).min(blue);
        let max = f32::from(max_byte);
        let spread = f32::from(spread_byte);
        let [red_f, green_f, blue_f] = [red, green, blue].map(f32::from);
        let sixths = if spread_byte == 0 {
            0.0
        } else if max_byte == red {
            ((green_f - blue_f) / spread).rem_euclid(6.0)
        } else if max_byte == green {
            (blue_f - red_f) / spread + 2.0
        } else {
            (red_f - green_f) / spread + 4.0
        };
        let saturation = if max_byte == 0 {
            0.0
        } else {
            spread / max * Saturation::MAX
        };
        Self {
            hue: Hue::new(sixths * 60.0),
            saturation: Saturation::new(saturation),
            value: Brightness::new(max / 255.0 * Brightness::MAX),
        }
    }

    /// The colour these stand for.
    pub(super) fn color(self) -> ThemeColor {
        let value = self.value.get() / Brightness::MAX;
        let chroma = value * (self.saturation.get() / Saturation::MAX);
        // 360 degrees is the same hue as 0.
        let sixths = (self.hue.get() / 60.0).rem_euclid(6.0);
        let second = chroma * (1.0 - (sixths.rem_euclid(2.0) - 1.0).abs());
        let (red, green, blue) = if sixths < 1.0 {
            (chroma, second, 0.0)
        } else if sixths < 2.0 {
            (second, chroma, 0.0)
        } else if sixths < 3.0 {
            (0.0, chroma, second)
        } else if sixths < 4.0 {
            (0.0, second, chroma)
        } else if sixths < 5.0 {
            (second, 0.0, chroma)
        } else {
            (chroma, 0.0, second)
        };
        let least = value - chroma;
        ThemeColor::new(byte(red + least), byte(green + least), byte(blue + least))
    }
}

/// The hue, saturation and value shown for a slot, kept beside its colour
/// because the colour cannot give all three back.
#[derive(Debug, Clone, Copy)]
struct HsvMemory {
    hsv: Hsv,
    /// The colour `hsv` was last in step with.
    color: ThemeColor,
}

impl HsvMemory {
    fn new(color: ThemeColor) -> Self {
        Self {
            hsv: Hsv::of(color),
            color,
        }
    }

    /// Take in a colour that may have been changed from elsewhere.
    fn follow(&mut self, color: ThemeColor) {
        if color == self.color {
            return;
        }
        let mut hsv = Hsv::of(color);
        let (red, green, blue) = color.rgb();
        if red == green && green == blue {
            hsv.hue = self.hsv.hue;
        }
        if (red, green, blue) == (0, 0, 0) {
            hsv.saturation = self.hsv.saturation;
        }
        *self = Self { hsv, color };
    }

    /// Take in a change made to the three numbers themselves, which must then
    /// stay as they were set.
    fn set(&mut self, hsv: Hsv) -> ThemeColor {
        self.hsv = hsv;
        self.color = hsv.color();
        self.color
    }
}

/// Why a custom theme cannot be given the name typed for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NameProblem {
    Blank,
    BuiltIn,
    Taken,
}

impl NameProblem {
    /// Why the theme `current` cannot be renamed `name`, which is trimmed.
    fn of(name: &str, current: Option<&str>, themes: &CustomThemesConfig) -> Option<Self> {
        if name.is_empty() {
            Some(Self::Blank)
        } else if check_name_is_not_built_in(name).is_err() {
            Some(Self::BuiltIn)
        } else {
            themes
                .names()
                .filter(|other| Some(*other) != current)
                .any(|other| other.trim() == name)
                .then_some(Self::Taken)
        }
    }

    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::Blank => "A name must not be empty or only spaces.",
            Self::BuiltIn => "A built-in theme has this name.",
            Self::Taken => "Another theme already has this name.",
        }
    }
}

/// What a colour box says while its text is refused.
pub(super) const COLOR_PROBLEM: &str = "Write a colour as \"#rrggbb\".";

/// The colour `text` stands for, spaces around it aside.
fn parse_color(text: &str) -> Option<ThemeColor> {
    text.trim().parse().ok()
}

/// A box of the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeBox {
    Name,
    Color(ColorSlot),
}

/// What the next frame should give the keyboard focus to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorFocus {
    Nothing,
    Box(ThemeBox),
}

/// Something that names a theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ThemeUser {
    DarkTheme,
    LightTheme,
    Preset(String),
}

impl ThemeUser {
    fn description(&self) -> String {
        match self {
            Self::DarkTheme => "the dark theme".to_owned(),
            Self::LightTheme => "the light theme".to_owned(),
            Self::Preset(name) => format!("preset \"{name}\""),
        }
    }
}

/// Why a theme was not deleted: it is still used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeleteRefusal {
    pub(super) theme: String,
    pub(super) users: Vec<ThemeUser>,
}

impl DeleteRefusal {
    pub(super) fn message(&self) -> String {
        let users: Vec<String> = self.users.iter().map(ThemeUser::description).collect();
        let list = match users.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => users.concat(),
        };
        format!("Not deleted. \"{}\" is used by {list}.", self.theme)
    }
}

/// Everything in the config that means the theme `name`.
fn users_of(name: &str, theme: &ThemeConfig, presets: &PresetsConfig) -> Vec<ThemeUser> {
    let mut users = Vec::new();
    // Not `dark_name`, which the deprecated `name` may override.
    if theme.effective_dark_name() == name {
        users.push(ThemeUser::DarkTheme);
    }
    if theme.light_name == name {
        users.push(ThemeUser::LightTheme);
    }
    users.extend(
        presets
            .iter()
            .filter(|(_, preset)| {
                [&preset.dark_theme, &preset.light_theme]
                    .into_iter()
                    .any(|used| used.as_deref() == Some(name))
            })
            .map(|(preset, _)| ThemeUser::Preset(preset.to_owned())),
    );
    users
}

/// Point every reference to the theme `from` at `to`.
fn rename_references(from: &str, to: &str, theme: &mut ThemeConfig, presets: &mut PresetsConfig) {
    let renamed = |used: &mut String| {
        if used == from {
            to.clone_into(used);
        }
    };
    // Where the deprecated `name` overrides it, `dark_name` is only the
    // default, and changing it would put it in force.
    if theme.effective_dark_name() == theme.dark_name {
        renamed(&mut theme.dark_name);
    }
    renamed(&mut theme.light_name);
    if let Some(name) = theme.name.as_mut() {
        renamed(name);
    }
    for preset in presets.by_name.values_mut() {
        for used in [&mut preset.dark_theme, &mut preset.light_theme]
            .into_iter()
            .flatten()
        {
            renamed(used);
        }
    }
}

/// A name for a copy of the theme shown as `source` that can be given to a
/// theme: `source copy`, or the first of `source copy 2`, `source copy 3`, …
/// that can.
fn copy_name(source: &str, themes: &CustomThemesConfig) -> String {
    let base = format!("{} copy", source.trim());
    let mut name = base.clone();
    let mut number: usize = 1;
    // Ends: only the names of the themes there are can be refused.
    while NameProblem::of(&name, None, themes).is_some() {
        number += 1;
        name = format!("{base} {number}");
    }
    name
}

/// The theme that holds every colour of `palette`.
fn theme_of(palette: &ThemePalette) -> CustomTheme {
    let color = |(red, green, blue)| ThemeColor::new(red, green, blue);
    CustomTheme {
        foreground: color(palette.foreground),
        background: color(palette.background),
        ansi: palette.ansi.map(color),
        cursor: Some(color(palette.cursor)),
        cursor_text: Some(color(palette.cursor_text)),
        selection_bg: Some(color(palette.selection_bg)),
        selection_fg: Some(color(palette.selection_fg)),
    }
}

/// The text boxes of one custom theme.
#[derive(Debug)]
struct Boxes {
    /// Keeps these boxes apart from every other theme's, across renames.
    id: u64,
    name: String,
    /// What has been typed into colour boxes. A box without an entry shows
    /// the colour the theme has.
    colors: BTreeMap<ColorSlot, String>,
}

/// The first box that stops the config being saved.
struct Unresolved {
    theme: String,
    place: ThemeBox,
    message: String,
}

impl Unresolved {
    fn status(&self) -> String {
        format!("Not saved. Theme \"{}\": {}", self.theme, self.message)
    }
}

/// The state of the custom theme editor.
///
/// The boxes are filled from the config when a theme is first shown and are
/// authoritative from then on, so the owner must call [`Self::forget`]
/// whenever it replaces the config underneath the editor.
#[derive(Debug)]
pub(super) struct ThemeEditor {
    /// The name of the custom theme being edited.
    selected: Option<String>,
    /// The boxes of every theme shown so far, by the name the config has.
    boxes: BTreeMap<String, Boxes>,
    /// The colour whose controls are shown.
    slot: ColorSlot,
    /// Why the last delete was refused, while it is still so.
    refused: Option<DeleteRefusal>,
    /// One per slot, for whichever theme is shown.
    hsv: BTreeMap<ColorSlot, HsvMemory>,
    focus: EditorFocus,
    /// The message [`Self::block_save`] last gave, while it may still be on
    /// the status line.
    reported: Option<String>,
    next_id: u64,
}

impl ThemeEditor {
    pub(super) const fn new() -> Self {
        Self {
            selected: None,
            boxes: BTreeMap::new(),
            slot: ColorSlot::Foreground,
            refused: None,
            hsv: BTreeMap::new(),
            focus: EditorFocus::Nothing,
            reported: None,
            next_id: 0,
        }
    }

    /// Drop the selection and every box, so that the next frame shows the
    /// config as it is. A message about a box that is gone leaves `status`.
    pub(super) fn forget(&mut self, status: &mut Option<String>) {
        if self.reported.is_some() && *status == self.reported {
            *status = None;
        }
        // The ids keep counting: egui remembers a box's undo history by id.
        *self = Self {
            next_id: self.next_id,
            ..Self::new()
        };
    }

    /// The name of the custom theme being edited.
    #[cfg(test)]
    pub(super) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Edit the custom theme `name`.
    pub(super) fn select(&mut self, name: &str) {
        self.selected = Some(name.to_owned());
    }

    /// Edit a custom theme that exists, the one already selected if it still
    /// does, and return its name.
    pub(super) fn ensure_selected(&mut self, themes: &CustomThemesConfig) -> Option<String> {
        if self
            .selected
            .as_deref()
            .is_none_or(|name| themes.get(name).is_none())
        {
            self.selected = themes.names().next().map(str::to_owned);
        }
        self.selected.clone()
    }

    /// The colour whose controls are shown.
    pub(super) const fn slot(&self) -> ColorSlot {
        self.slot
    }

    /// Show the controls of `slot`.
    pub(super) const fn choose_slot(&mut self, slot: ColorSlot) {
        self.slot = slot;
    }

    /// What keeps the boxes of `theme` apart from any other theme's, and stays
    /// the same when it is renamed.
    pub(super) fn box_id(&mut self, theme: &str) -> u64 {
        self.boxes_of(theme).id
    }

    /// Why the theme selected was not deleted, until that is no longer so or
    /// another theme is selected.
    pub(super) fn refusal(
        &mut self,
        theme: &ThemeConfig,
        presets: &PresetsConfig,
    ) -> Option<String> {
        self.refused = self.refused.take().filter(|refused| {
            self.selected.as_ref() == Some(&refused.theme)
                && users_of(&refused.theme, theme, presets) == refused.users
        });
        self.refused.as_ref().map(DeleteRefusal::message)
    }

    /// What to focus, which is then not asked for again.
    pub(super) const fn take_focus(&mut self) -> EditorFocus {
        std::mem::replace(&mut self.focus, EditorFocus::Nothing)
    }

    fn boxes_of(&mut self, theme: &str) -> &mut Boxes {
        let next_id = &mut self.next_id;
        self.boxes.entry(theme.to_owned()).or_insert_with(|| {
            *next_id = next_id.wrapping_add(1);
            Boxes {
                id: *next_id,
                name: theme.to_owned(),
                colors: BTreeMap::new(),
            }
        })
    }

    /// What the name box of `theme` holds.
    pub(super) fn name_text<'a>(&'a self, theme: &'a str) -> &'a str {
        self.boxes.get(theme).map_or(theme, |boxes| &boxes.name)
    }

    /// Why the name box of `theme` is refused. The name the theme has is
    /// accepted whatever it holds, since it may have come from the config.
    pub(super) fn name_problem(
        &self,
        themes: &CustomThemesConfig,
        theme: &str,
    ) -> Option<NameProblem> {
        let boxes = self.boxes.get(theme)?;
        let name = boxes.name.trim();
        (boxes.name != theme && name != theme)
            .then(|| NameProblem::of(name, Some(theme), themes))
            .flatten()
    }

    /// The name box of `theme` now holds `text`. The theme is renamed, and
    /// every reference to it with it, if the name can be used.
    pub(super) fn type_name(&mut self, draft: &mut ThemeDraft<'_>, theme: &str, text: &str) {
        text.clone_into(&mut self.boxes_of(theme).name);
        self.settle(draft);
    }

    /// Rename every theme whose box holds a usable new name. Runs after
    /// anything that could free a name.
    fn settle(&mut self, draft: &mut ThemeDraft<'_>) {
        while self.rename_one(draft) {}
    }

    fn rename_one(&mut self, draft: &mut ThemeDraft<'_>) -> bool {
        let Some((from, to)) = self.boxes.iter().find_map(|(key, boxes)| {
            let name = boxes.name.trim();
            (boxes.name != *key
                && name != key
                && NameProblem::of(name, Some(key), draft.custom_themes).is_none())
            .then(|| (key.clone(), name.to_owned()))
        }) else {
            return false;
        };
        let Some(theme) = draft.custom_themes.remove(&from) else {
            self.boxes.remove(&from);
            return true;
        };
        draft.custom_themes.set(to.clone(), theme);
        rename_references(&from, &to, draft.theme, draft.presets);
        if let Some(boxes) = self.boxes.remove(&from) {
            self.boxes.insert(to.clone(), boxes);
        }
        if self.selected.as_ref() == Some(&from) {
            self.selected = Some(to);
        }
        true
    }

    /// Add a copy of the theme the config calls `source`, custom or built-in,
    /// select it and return its name.
    pub(super) fn duplicate(&mut self, draft: &mut ThemeDraft<'_>, source: &str) -> Option<String> {
        let (theme, shown) = if let Some(theme) = draft.custom_themes.get(source) {
            (theme.clone(), source.to_owned())
        } else {
            let palette = themes::by_slug(source)?;
            (theme_of(palette), palette.name.to_string())
        };
        let name = copy_name(&shown, draft.custom_themes);
        draft.custom_themes.set(name.clone(), theme);
        self.boxes.remove(&name);
        self.select(&name);
        self.focus = EditorFocus::Box(ThemeBox::Name);
        Some(name)
    }

    /// Delete the custom theme `name` and select the one after it, or else the
    /// one before.
    ///
    /// # Errors
    ///
    /// [`DeleteRefusal`] while anything uses the theme. [`Self::refusal`]
    /// keeps it to be shown.
    pub(super) fn delete(
        &mut self,
        draft: &mut ThemeDraft<'_>,
        name: &str,
    ) -> Result<(), DeleteRefusal> {
        let users = users_of(name, draft.theme, draft.presets);
        if !users.is_empty() {
            let refused = DeleteRefusal {
                theme: name.to_owned(),
                users,
            };
            self.refused = Some(refused.clone());
            return Err(refused);
        }
        if draft.custom_themes.remove(name).is_none() {
            return Ok(());
        }
        // Neither key may be left naming a theme that is gone. A `dark_name`
        // that does so without being in use is overridden by `name`, whose
        // theme stays in use when it is written there instead.
        if draft.theme.dark_name == name
            && let Some(legacy) = draft.theme.name.take()
        {
            draft.theme.dark_name = legacy;
        }
        if draft.theme.name.as_deref() == Some(name) {
            draft.theme.name = None;
        }
        self.boxes.remove(name);
        if self.selected.as_deref() == Some(name) {
            self.selected = draft
                .custom_themes
                .names()
                .find(|other| *other > name)
                .or_else(|| draft.custom_themes.names().last())
                .map(str::to_owned);
        }
        self.settle(draft);
        Ok(())
    }

    /// What the colour box of `slot` holds, for the theme `theme`.
    pub(super) fn color_text(
        &self,
        themes: &CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
    ) -> String {
        let current = themes.resolve(theme).map(|palette| slot.color(&palette));
        let typed = self
            .boxes
            .get(theme)
            .and_then(|boxes| boxes.colors.get(&slot));
        match (typed, current) {
            // Text for another colour than the theme now has is out of date.
            (Some(text), current) if parse_color(text).is_none_or(|c| Some(c) == current) => {
                text.clone()
            }
            (_, Some(current)) => current.to_string(),
            (_, None) => String::new(),
        }
    }

    /// Whether the colour box of `slot` is refused.
    pub(super) fn color_problem(&self, theme: &str, slot: ColorSlot) -> Option<&'static str> {
        let text = self.boxes.get(theme)?.colors.get(&slot)?;
        parse_color(text).is_none().then_some(COLOR_PROBLEM)
    }

    /// The colour box of `slot` now holds `text`. The theme takes the colour
    /// if it is one, and keeps the one it has if not.
    pub(super) fn type_color(
        &mut self,
        themes: &mut CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
        text: &str,
    ) {
        if themes.get(theme).is_none() {
            return;
        }
        self.boxes_of(theme).colors.insert(slot, text.to_owned());
        if let Some(color) = parse_color(text) {
            change(themes, theme, |edited| slot.write(edited, color));
        }
    }

    /// The hue, saturation and value of `slot` in the theme `theme`.
    pub(super) fn hsv(
        &mut self,
        themes: &CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
    ) -> Option<Hsv> {
        let color = slot.color(themes.resolve(theme).as_deref()?);
        let memory = self
            .hsv
            .entry(slot)
            .or_insert_with(|| HsvMemory::new(color));
        memory.follow(color);
        Some(memory.hsv)
    }

    /// Give `slot` of the theme `theme` the colour `hsv` stands for.
    pub(super) fn set_hsv(
        &mut self,
        themes: &mut CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
        hsv: Hsv,
    ) {
        let Some(palette) = themes.resolve(theme) else {
            return;
        };
        let color = self
            .hsv
            .entry(slot)
            .or_insert_with(|| HsvMemory::new(slot.color(&palette)))
            .set(hsv);
        if change(themes, theme, |edited| slot.write(edited, color)) {
            self.drop_typed(theme, slot);
        }
    }

    /// Leave `slot` out of the theme `theme`, to be derived. A required slot
    /// stays as it is.
    pub(super) fn set_automatic(
        &mut self,
        themes: &mut CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
    ) {
        if change(themes, theme, |edited| slot.leave_out(edited)) {
            self.drop_typed(theme, slot);
        }
    }

    /// Write `slot` in the theme `theme`, as the colour it is derived as, so
    /// that nothing looks different.
    pub(super) fn set_manual(
        &mut self,
        themes: &mut CustomThemesConfig,
        theme: &str,
        slot: ColorSlot,
    ) {
        let Some(color) = themes.resolve(theme).map(|palette| slot.color(&palette)) else {
            return;
        };
        if change(themes, theme, |edited| slot.write(edited, color)) {
            self.drop_typed(theme, slot);
        }
    }

    /// The box of `slot` shows the theme's colour again.
    fn drop_typed(&mut self, theme: &str, slot: ColorSlot) {
        if let Some(boxes) = self.boxes.get_mut(theme) {
            boxes.colors.remove(&slot);
        }
    }

    fn first_unresolved(&self, themes: &CustomThemesConfig) -> Option<Unresolved> {
        self.boxes.iter().find_map(|(theme, boxes)| {
            let name = self
                .name_problem(themes, theme)
                .map(|problem| (ThemeBox::Name, problem.message().to_owned()));
            let color = || {
                boxes.colors.keys().find_map(|&slot| {
                    let problem = self.color_problem(theme, slot)?;
                    let message = format!("{}: {problem}", slot.display_name());
                    Some((ThemeBox::Color(slot), message))
                })
            };
            name.or_else(color).map(|(place, message)| Unresolved {
                theme: theme.clone(),
                place,
                message,
            })
        })
    }

    /// Whether any box holds text the draft could not take.
    pub(super) fn has_unresolved(&self, themes: &CustomThemesConfig) -> bool {
        self.first_unresolved(themes).is_some()
    }

    /// Apply what can be applied. If a box still cannot be, select its theme,
    /// ask for the focus on it and return what to fix; the config must then
    /// not be saved.
    pub(super) fn block_save(&mut self, draft: &mut ThemeDraft<'_>) -> Option<String> {
        self.settle(draft);
        let unresolved = self.first_unresolved(draft.custom_themes);
        if let Some(unresolved) = &unresolved {
            self.select(&unresolved.theme);
            if let ThemeBox::Color(slot) = unresolved.place {
                self.slot = slot;
            }
            self.focus = EditorFocus::Box(unresolved.place);
        }
        self.reported = unresolved.as_ref().map(Unresolved::status);
        self.reported.clone()
    }

    /// Keep the message [`Self::block_save`] put on the status line true: it
    /// names what still blocks saving, and goes once nothing does. Any other
    /// message is left alone.
    pub(super) fn update_status(
        &mut self,
        themes: &CustomThemesConfig,
        status: &mut Option<String>,
    ) {
        if self.reported.is_none() {
            return;
        }
        if *status != self.reported {
            self.reported = None;
            return;
        }
        self.reported = self
            .first_unresolved(themes)
            .as_ref()
            .map(Unresolved::status);
        status.clone_from(&self.reported);
    }
}

/// What a change to a theme did.
fn change(
    themes: &mut CustomThemesConfig,
    name: &str,
    edit: impl FnOnce(&mut CustomTheme),
) -> bool {
    let Some(mut theme) = themes.get(name).cloned() else {
        return false;
    };
    edit(&mut theme);
    themes.set(name.to_owned(), theme);
    true
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use freminal_common::config::{Config, load_config, save_config};
    use freminal_common::preset::Preset;

    use super::*;

    const RED: ColorSlot = ColorSlot::Ansi(AnsiIntensity::Normal, AnsiColor::Red);

    fn hex(text: &str) -> ThemeColor {
        text.parse().expect(text)
    }

    /// A theme whose colours are all `level`, with nothing optional set.
    fn grey(level: u8) -> CustomTheme {
        let grey = ThemeColor::new(level, level, level);
        CustomTheme {
            foreground: ThemeColor::new(0xee, 0xee, 0xee),
            background: ThemeColor::new(0x11, 0x11, 0x11),
            ansi: [grey; 16],
            cursor: None,
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        }
    }

    fn config(names: &[&str]) -> Config {
        let mut config = Config::default();
        for (level, name) in (100_u8..).zip(names) {
            config.custom_themes.set((*name).to_owned(), grey(level));
        }
        config
    }

    fn draft(config: &mut Config) -> ThemeDraft<'_> {
        ThemeDraft {
            custom_themes: &mut config.custom_themes,
            theme: &mut config.theme,
            presets: &mut config.presets,
        }
    }

    fn preset(dark: Option<&str>, light: Option<&str>) -> Preset {
        Preset {
            dark_theme: dark.map(str::to_owned),
            light_theme: light.map(str::to_owned),
            ..Preset::default()
        }
    }

    /// Save the draft and read it back, which validates it.
    fn loads(config: &Config) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        save_config(config, Some(&path)).expect("save");
        let loaded =
            load_config(Some(&path)).unwrap_or_else(|error| panic!("{error}\n{:?}", config.theme));
        assert_eq!(loaded.custom_themes, config.custom_themes);
    }

    fn names(config: &Config) -> Vec<&str> {
        config.custom_themes.names().collect()
    }

    fn theme<'a>(config: &'a Config, name: &str) -> &'a CustomTheme {
        config.custom_themes.get(name).expect(name)
    }

    // ── Colour text ──────────────────────────────────────────────────

    #[test]
    fn a_colour_takes_surrounding_spaces_and_either_case() {
        let mut config = config(&["mine"]);
        let mut editor = ThemeEditor::new();

        editor.type_color(&mut config.custom_themes, "mine", RED, "  #AbCdEf ");

        assert_eq!(theme(&config, "mine").ansi[1], hex("#abcdef"));
        assert_eq!(editor.color_problem("mine", RED), None);
        // The box keeps what was typed.
        assert_eq!(
            editor.color_text(&config.custom_themes, "mine", RED),
            "  #AbCdEf "
        );
    }

    #[test]
    fn a_refused_colour_keeps_the_last_good_one_and_says_the_form() {
        for text in [
            "", "#", "#12345", "#1234567", "123456", "#12345g", "# 12345",
        ] {
            let mut config = config(&["mine"]);
            let mut editor = ThemeEditor::new();
            editor.type_color(&mut config.custom_themes, "mine", RED, "#123456");

            editor.type_color(&mut config.custom_themes, "mine", RED, text);

            assert_eq!(theme(&config, "mine").ansi[1], hex("#123456"), "{text:?}");
            let problem = editor.color_problem("mine", RED).expect(text);
            assert!(problem.contains("#rrggbb"), "{problem}");
            assert_eq!(editor.color_text(&config.custom_themes, "mine", RED), text);
        }
    }

    #[test]
    fn a_box_shows_a_colour_changed_from_elsewhere() {
        let mut config = config(&["mine"]);
        let mut editor = ThemeEditor::new();
        editor.type_color(&mut config.custom_themes, "mine", RED, "#123456");

        config.custom_themes.set("mine".to_owned(), grey(1));

        assert_eq!(
            editor.color_text(&config.custom_themes, "mine", RED),
            "#010101"
        );
    }

    // ── HSV ──────────────────────────────────────────────────────────

    #[test]
    fn every_sampled_colour_survives_the_way_to_hsv_and_back() {
        let sample: Vec<u8> = (0_u8..=255).step_by(5).chain([1, 127, 128, 254]).collect();
        let greys = (0_u8..=255).map(|level| ThemeColor::new(level, level, level));
        let cube = sample.iter().flat_map(|&red| {
            sample.iter().flat_map(move |&green| {
                (0_u8..=255)
                    .step_by(3)
                    .map(move |blue| ThemeColor::new(red, green, blue))
            })
        });
        let corners = [0, 255].into_iter().flat_map(|red| {
            [0, 255]
                .into_iter()
                .flat_map(move |green| [0, 255].map(|blue| ThemeColor::new(red, green, blue)))
        });
        for color in greys.chain(cube).chain(corners) {
            assert_eq!(Hsv::of(color).color(), color);
        }
    }

    #[test]
    fn hsv_reads_the_primaries_and_keeps_within_bounds() {
        let parts = |text| {
            let hsv = Hsv::of(hex(text));
            (hsv.hue.get(), hsv.saturation.get(), hsv.value.get())
        };
        assert_eq!(parts("#ff0000"), (0.0, 100.0, 100.0));
        assert_eq!(parts("#00ff00"), (120.0, 100.0, 100.0));
        assert_eq!(parts("#0000ff"), (240.0, 100.0, 100.0));
        assert_eq!(parts("#000000"), (0.0, 0.0, 0.0));
        assert_eq!(Hue::new(400.0).get(), 360.0);
        assert_eq!(Saturation::new(-1.0).get(), 0.0);
        assert_eq!(Brightness::new(f32::NAN).get(), 0.0);
        let full = |degrees| Hsv {
            hue: Hue::new(degrees),
            saturation: Saturation::new(100.0),
            value: Brightness::new(100.0),
        };
        assert_eq!(full(360.0).color(), full(0.0).color());
    }

    fn some_hsv() -> Hsv {
        Hsv {
            hue: Hue::new(211.5),
            saturation: Saturation::new(60.0),
            value: Brightness::new(80.0),
        }
    }

    /// `some_hsv` set on the red slot of a theme.
    fn edited() -> (Config, ThemeEditor) {
        let mut config = config(&["mine"]);
        let mut editor = ThemeEditor::new();
        editor.set_hsv(&mut config.custom_themes, "mine", RED, some_hsv());
        (config, editor)
    }

    #[test]
    fn saturation_to_nothing_and_back_restores_the_hue() {
        let (mut config, mut editor) = edited();
        let before = theme(&config, "mine").ansi[1];
        let grey = Hsv {
            saturation: Saturation::new(0.0),
            ..some_hsv()
        };

        editor.set_hsv(&mut config.custom_themes, "mine", RED, grey);
        let shown = editor.hsv(&config.custom_themes, "mine", RED).expect("hsv");
        assert_eq!(shown, grey);
        editor.set_hsv(
            &mut config.custom_themes,
            "mine",
            RED,
            Hsv {
                saturation: some_hsv().saturation,
                ..shown
            },
        );

        assert_eq!(theme(&config, "mine").ansi[1], before);
    }

    #[test]
    fn value_to_nothing_and_back_restores_hue_and_saturation() {
        let (mut config, mut editor) = edited();
        let before = theme(&config, "mine").ansi[1];
        let black = Hsv {
            value: Brightness::new(0.0),
            ..some_hsv()
        };

        editor.set_hsv(&mut config.custom_themes, "mine", RED, black);
        let shown = editor.hsv(&config.custom_themes, "mine", RED).expect("hsv");
        assert_eq!(shown, black);
        editor.set_hsv(
            &mut config.custom_themes,
            "mine",
            RED,
            Hsv {
                value: some_hsv().value,
                ..shown
            },
        );

        assert_eq!(theme(&config, "mine").ansi[1], before);
    }

    #[test]
    fn a_change_made_in_hsv_is_not_recomputed() {
        // These stand for a colour whose own hue and saturation differ a
        // little, by rounding.
        let (config, mut editor) = edited();

        let shown = editor.hsv(&config.custom_themes, "mine", RED).expect("hsv");

        assert_eq!(shown, some_hsv());
        assert_ne!(Hsv::of(theme(&config, "mine").ansi[1]), some_hsv());
    }

    #[test]
    fn a_colour_from_outside_is_recomputed_keeping_what_it_cannot_say() {
        let (mut config, mut editor) = edited();
        let read = |config: &mut Config, editor: &mut ThemeEditor, text: &str| {
            editor.type_color(&mut config.custom_themes, "mine", RED, text);
            editor.hsv(&config.custom_themes, "mine", RED).expect("hsv")
        };

        // A colour of its own: all three are read from it.
        let green = read(&mut config, &mut editor, "#00ff00");
        assert_eq!(green, Hsv::of(hex("#00ff00")));
        // Grey: the hue stays.
        let grey = read(&mut config, &mut editor, "#808080");
        assert_eq!(grey.hue, green.hue);
        assert_eq!(grey.saturation, Saturation::new(0.0));
        assert_eq!(grey.value, Hsv::of(hex("#808080")).value);
        // Black: the hue and the saturation stay.
        read(&mut config, &mut editor, "#00ff00");
        let black = read(&mut config, &mut editor, "#000000");
        assert_eq!(black.hue, green.hue);
        assert_eq!(black.saturation, green.saturation);
        assert_eq!(black.value, Brightness::new(0.0));
    }

    #[test]
    fn a_grey_in_another_theme_keeps_the_hue_shown() {
        let mut config = config(&["mine", "other"]);
        let mut editor = ThemeEditor::new();
        editor.set_hsv(&mut config.custom_themes, "mine", RED, some_hsv());

        let shown = editor
            .hsv(&config.custom_themes, "other", RED)
            .expect("hsv");

        assert_eq!(shown.hue, some_hsv().hue);
        assert_eq!(shown.saturation, Saturation::new(0.0));
    }

    // ── Slots ────────────────────────────────────────────────────────

    #[test]
    fn the_22_slots_have_their_own_names_and_places() {
        let names: BTreeSet<_> = ColorSlot::ALL.map(ColorSlot::display_name).into();
        assert_eq!(names.len(), 22);
        assert_eq!(RED.display_name(), "Red");
        assert_eq!(
            ColorSlot::Ansi(AnsiIntensity::Bright, AnsiColor::Red).display_name(),
            "Bright red"
        );
        assert_eq!(ColorSlot::SelectionText.display_name(), "Selected text");

        // Each writes one colour of its own, and reads it back.
        let mut written = grey(0);
        for (level, slot) in (1_u8..).zip(ColorSlot::ALL) {
            slot.write(&mut written, ThemeColor::new(level, 0, 0));
        }
        let mut themes = CustomThemesConfig::default();
        themes.set("mine".to_owned(), written);
        let palette = themes.resolve("mine").expect("mine");
        for (level, slot) in (1_u8..).zip(ColorSlot::ALL) {
            assert_eq!(
                slot.color(&palette),
                ThemeColor::new(level, 0, 0),
                "{slot:?}"
            );
        }
        for (index, color) in (7_u8..).zip(theme_of(&palette).ansi) {
            assert_eq!(color, ThemeColor::new(index, 0, 0));
        }
    }

    #[test]
    fn an_optional_colour_turns_manual_unchanged_and_automatic_by_leaving_it_out() {
        for slot in ColorSlot::ALL {
            let mut config = config(&["mine"]);
            let mut editor = ThemeEditor::new();
            let before = theme(&config, "mine").clone();
            let palette = config.custom_themes.resolve("mine").expect("mine");

            if slot.source(&before) == ColorSource::Required {
                editor.set_automatic(&mut config.custom_themes, "mine", slot);
                editor.set_manual(&mut config.custom_themes, "mine", slot);
                assert_eq!(theme(&config, "mine"), &before, "{slot:?}");
                continue;
            }
            editor.set_manual(&mut config.custom_themes, "mine", slot);
            assert_eq!(
                slot.source(theme(&config, "mine")),
                ColorSource::Manual,
                "{slot:?}"
            );
            assert_eq!(
                config.custom_themes.resolve("mine").as_deref(),
                Some(&*palette),
                "{slot:?}"
            );

            editor.type_color(&mut config.custom_themes, "mine", slot, "bad");
            editor.set_automatic(&mut config.custom_themes, "mine", slot);
            assert_eq!(theme(&config, "mine"), &before, "{slot:?}");
            assert_eq!(editor.color_problem("mine", slot), None, "{slot:?}");
        }
    }

    // ── Duplicate ────────────────────────────────────────────────────

    #[test]
    fn a_copy_of_a_built_in_theme_holds_all_its_colours() {
        for built_in in themes::all_themes() {
            let mut config = config(&[]);
            let mut editor = ThemeEditor::new();

            let name = editor
                .duplicate(&mut draft(&mut config), &built_in.slug)
                .expect("a copy");

            assert_eq!(name, format!("{} copy", built_in.name));
            let palette = config.custom_themes.resolve(&name).expect("the copy");
            for slot in ColorSlot::ALL {
                assert_eq!(slot.color(&palette), slot.color(built_in), "{slot:?}");
                assert_ne!(
                    slot.source(theme(&config, &name)),
                    ColorSource::Automatic,
                    "{slot:?}"
                );
            }
            assert_eq!(editor.selected(), Some(name.as_str()));
            assert_eq!(editor.take_focus(), EditorFocus::Box(ThemeBox::Name));
            assert_eq!(editor.take_focus(), EditorFocus::Nothing);
            loads(&config);
        }
    }

    #[test]
    fn a_copy_of_a_custom_theme_is_that_theme() {
        // The second replaces a built-in theme, and is what its slug means.
        for source in ["mine", "dracula"] {
            let mut config = config(&["mine", "dracula"]);
            let mut editor = ThemeEditor::new();

            let name = editor
                .duplicate(&mut draft(&mut config), source)
                .expect("a copy");

            assert_eq!(name, format!("{source} copy"));
            assert_eq!(theme(&config, &name), theme(&config, source));
        }
        let mut config = config(&[]);
        let nothing = ThemeEditor::new().duplicate(&mut draft(&mut config), "no such");
        assert_eq!(nothing, None);
        assert!(config.custom_themes.is_empty());
    }

    #[test]
    fn a_copy_gets_the_first_name_that_is_free() {
        // The second holds "copy 2" but for spaces, which counts.
        let mut config = config(&["mine", "mine copy", " mine copy 2 "]);
        let mut editor = ThemeEditor::new();

        for number in 3..40 {
            let name = editor
                .duplicate(&mut draft(&mut config), "mine")
                .expect("a copy");
            assert_eq!(name, format!("mine copy {number}"));
        }
        let spaced = editor
            .duplicate(&mut draft(&mut config), " mine copy 2 ")
            .expect("a copy");
        assert_eq!(spaced, "mine copy 2 copy");
    }

    // ── Names ────────────────────────────────────────────────────────

    #[test]
    fn a_name_that_cannot_be_used_is_refused_and_changes_nothing() {
        for (text, problem) in [
            ("", NameProblem::Blank),
            ("   ", NameProblem::Blank),
            ("nord", NameProblem::BuiltIn),
            (" DRACULA ", NameProblem::BuiltIn),
            ("Catppuccin Mocha", NameProblem::BuiltIn),
            ("other", NameProblem::Taken),
            ("  other  ", NameProblem::Taken),
            ("spaced", NameProblem::Taken),
        ] {
            let mut config = config(&["mine", "other", " spaced "]);
            config.theme.dark_name = "mine".to_owned();
            let before = config.clone();
            let mut editor = ThemeEditor::new();

            editor.type_name(&mut draft(&mut config), "mine", text);

            assert_eq!(config.custom_themes, before.custom_themes, "{text:?}");
            assert_eq!(config.theme.dark_name, "mine");
            assert_eq!(
                editor.name_problem(&config.custom_themes, "mine"),
                Some(problem),
                "{text:?}"
            );
            assert_eq!(editor.name_text("mine"), text);
            assert!(editor.has_unresolved(&config.custom_themes));
        }
    }

    #[test]
    fn a_usable_name_is_trimmed_and_case_tells_two_themes_apart() {
        let mut config = config(&["mine", "other"]);
        let mut editor = ThemeEditor::new();
        editor.select("mine");

        editor.type_name(&mut draft(&mut config), "mine", "  Other ");

        assert_eq!(names(&config), ["Other", "other"]);
        assert_eq!(editor.selected(), Some("Other"));
        // The box still holds what was typed, and nothing is wrong with it.
        assert_eq!(editor.name_text("Other"), "  Other ");
        assert!(!editor.has_unresolved(&config.custom_themes));
        loads(&config);
    }

    #[test]
    fn a_loaded_name_that_breaks_a_rule_stays_until_it_is_edited() {
        let mut config = config(&["Nord", "a", " a "]);
        let before = config.custom_themes.clone();
        let mut editor = ThemeEditor::new();
        for name in ["Nord", "a", " a "] {
            editor.type_name(&mut draft(&mut config), name, name);
        }

        assert_eq!(editor.block_save(&mut draft(&mut config)), None);
        assert_eq!(config.custom_themes, before);

        editor.type_name(&mut draft(&mut config), "Nord", "Nord ");
        assert_eq!(
            editor.name_problem(&config.custom_themes, "Nord"),
            None,
            "trimmed, it is the name it has"
        );
        editor.type_name(&mut draft(&mut config), " a ", " a");
        assert_eq!(
            editor.name_problem(&config.custom_themes, " a "),
            Some(NameProblem::Taken)
        );
    }

    #[test]
    fn a_loaded_name_with_spaces_is_not_trimmed_by_leaving_it_alone() {
        let mut config = config(&[" lone "]);
        let mut editor = ThemeEditor::new();
        editor.type_name(&mut draft(&mut config), " lone ", " lone ");

        assert_eq!(editor.block_save(&mut draft(&mut config)), None);
        assert_eq!(names(&config), [" lone "]);
    }

    #[test]
    fn a_name_freed_by_deleting_its_theme_is_then_taken_up() {
        let mut config = config(&["mine", "other"]);
        let mut editor = ThemeEditor::new();
        editor.type_name(&mut draft(&mut config), "mine", "other");

        editor
            .delete(&mut draft(&mut config), "other")
            .expect("not in use");

        assert_eq!(names(&config), ["other"]);
        assert!(!editor.has_unresolved(&config.custom_themes));
    }

    // ── Rename ───────────────────────────────────────────────────────

    /// `name` in every place a theme can be named.
    fn used_everywhere(name: &str) -> Config {
        let mut config = config(&[name, "other"]);
        config.theme.dark_name = name.to_owned();
        config.theme.light_name = name.to_owned();
        config.theme.name = Some(name.to_owned());
        config
            .presets
            .by_name
            .insert("work".to_owned(), preset(Some(name), Some(name)));
        config
            .presets
            .by_name
            .insert("play".to_owned(), preset(Some("other"), Some("nord")));
        config
    }

    #[test]
    fn a_rename_takes_every_reference_with_it_and_no_other() {
        // The second replaces a built-in theme: its references meant it.
        for old in ["mine", "dracula"] {
            let mut config = used_everywhere(old);
            let mut editor = ThemeEditor::new();

            editor.type_name(&mut draft(&mut config), old, "new");

            assert_eq!(config.theme.dark_name, "new", "{old}");
            assert_eq!(config.theme.light_name, "new");
            assert_eq!(config.theme.name.as_deref(), Some("new"));
            assert_eq!(
                config.presets.get("work"),
                Some(&preset(Some("new"), Some("new")))
            );
            assert_eq!(
                config.presets.get("play"),
                Some(&preset(Some("other"), Some("nord")))
            );
            loads(&config);
        }
    }

    #[test]
    fn a_reference_differing_only_in_case_or_spaces_is_left_alone() {
        let mut config = config(&["mine", "Mine"]);
        config.theme.dark_name = "Mine".to_owned();

        ThemeEditor::new().type_name(&mut draft(&mut config), "mine", "new");

        assert_eq!(config.theme.dark_name, "Mine");
    }

    #[test]
    fn the_legacy_name_in_force_is_renamed_and_the_overridden_default_is_not() {
        let mut config = config(&["catppuccin-mocha", "mine"]);
        config.theme.name = Some("mine".to_owned());

        let mut editor = ThemeEditor::new();
        editor.type_name(&mut draft(&mut config), "mine", "new");
        editor.type_name(&mut draft(&mut config), "catppuccin-mocha", "moved");

        assert_eq!(config.theme.effective_dark_name(), "new");
        assert_eq!(config.theme.dark_name, "catppuccin-mocha");
        loads(&config);
    }

    // ── Delete ───────────────────────────────────────────────────────

    #[test]
    fn a_theme_in_use_is_not_deleted_and_the_message_names_each_user() {
        for name in ["mine", "dracula"] {
            let mut config = used_everywhere(name);
            let before = config.clone();

            let refusal = ThemeEditor::new()
                .delete(&mut draft(&mut config), name)
                .expect_err("in use");

            assert_eq!(
                refusal.message(),
                format!(
                    "Not deleted. \"{name}\" is used by the dark theme, the light theme \
                     and preset \"work\"."
                )
            );
            assert_eq!(config.custom_themes, before.custom_themes);
        }
    }

    #[test]
    fn each_kind_of_reference_alone_stops_a_delete() {
        type Use = fn(&mut Config);
        let uses: [(Use, ThemeUser); 5] = [
            (
                |c| c.theme.dark_name = "mine".to_owned(),
                ThemeUser::DarkTheme,
            ),
            (
                |c| c.theme.name = Some("mine".to_owned()),
                ThemeUser::DarkTheme,
            ),
            (
                |c| c.theme.light_name = "mine".to_owned(),
                ThemeUser::LightTheme,
            ),
            (
                |c| {
                    c.presets
                        .by_name
                        .insert("p".to_owned(), preset(Some("mine"), None));
                },
                ThemeUser::Preset("p".to_owned()),
            ),
            (
                |c| {
                    c.presets
                        .by_name
                        .insert("p".to_owned(), preset(None, Some("mine")));
                },
                ThemeUser::Preset("p".to_owned()),
            ),
        ];
        for (make, user) in uses {
            let mut config = config(&["mine"]);
            make(&mut config);

            let refusal = ThemeEditor::new()
                .delete(&mut draft(&mut config), "mine")
                .expect_err("in use");

            assert_eq!(refusal.users, [user]);
            assert_eq!(names(&config), ["mine"]);
        }
    }

    #[test]
    fn an_overridden_dark_name_gives_way_to_the_name_in_force() {
        // The deprecated `name` is in force, and `dark_name` still names the
        // theme that replaces the built-in one, which nothing shows.
        let mut config = config(&["catppuccin-mocha"]);
        config.theme.name = Some("nord".to_owned());
        assert_eq!(config.theme.effective_dark_name(), "nord", "setup");

        ThemeEditor::new()
            .delete(&mut draft(&mut config), "catppuccin-mocha")
            .expect("not in use");

        assert_eq!(config.theme.effective_dark_name(), "nord");
        assert_eq!(config.theme.dark_name, "nord");
        assert_eq!(config.theme.name, None);
        assert!(config.custom_themes.is_empty());
        loads(&config);
    }

    #[test]
    fn an_unused_theme_is_deleted_and_its_neighbour_selected() {
        let mut config = config(&["a", "b", "c"]);
        let mut editor = ThemeEditor::new();
        editor.select("b");

        editor.delete(&mut draft(&mut config), "b").expect("unused");
        assert_eq!(editor.selected(), Some("c"));
        editor.delete(&mut draft(&mut config), "c").expect("unused");
        assert_eq!(editor.selected(), Some("a"));
        editor.delete(&mut draft(&mut config), "a").expect("unused");
        assert_eq!(editor.selected(), None);
        assert!(config.custom_themes.is_empty());
        assert_eq!(editor.delete(&mut draft(&mut config), "a"), Ok(()));
    }

    #[test]
    fn an_overridden_legacy_name_does_not_outlive_its_theme() {
        let mut config = config(&["mine"]);
        config.theme.dark_name = "nord".to_owned();
        config.theme.name = Some("mine".to_owned());

        ThemeEditor::new()
            .delete(&mut draft(&mut config), "mine")
            .expect("not in use");

        assert_eq!(config.theme.name, None);
        loads(&config);
    }

    /// A small fixed sequence of numbers, so that a failure repeats.
    struct Picks(u64);

    impl Picks {
        fn index(&mut self, len: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).expect("fits") % len
        }

        fn of<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.index(from.len())]
        }
    }

    /// The colours everything that names a theme shows.
    fn shown(config: &Config) -> Vec<Option<(ThemeColor, ThemeColor)>> {
        let resolve = |name: &str| {
            config
                .custom_themes
                .resolve(name)
                .map(|palette| (ColorSlot::Background.color(&palette), RED.color(&palette)))
        };
        let mut shown = vec![
            resolve(config.theme.effective_dark_name()),
            resolve(&config.theme.light_name),
        ];
        for (_, preset) in config.presets.iter() {
            shown.extend(
                [&preset.dark_theme, &preset.light_theme]
                    .into_iter()
                    .flatten()
                    .map(|name| resolve(name)),
            );
        }
        shown
    }

    // In three parts, to keep each well inside the time a test is given.
    #[test]
    fn no_sequence_of_changes_leaves_a_config_that_does_not_load() {
        assert_every_change_leaves_a_config_that_loads(0..50);
    }

    #[test]
    fn no_later_sequence_of_changes_leaves_a_config_that_does_not_load() {
        assert_every_change_leaves_a_config_that_loads(50..100);
    }

    #[test]
    fn no_last_sequence_of_changes_leaves_a_config_that_does_not_load() {
        assert_every_change_leaves_a_config_that_loads(100..150);
    }

    fn assert_every_change_leaves_a_config_that_loads(seeds: std::ops::Range<u64>) {
        let start = ["mine", "dracula", "catppuccin-mocha", "Nord", " spaced "];
        let typed = [
            "", "  ", "nord", "new", " new ", "New", "mine", "spaced", "dracula", "x y",
        ];
        for seed in seeds {
            let mut picks = Picks(seed);
            let mut config = config(&start);
            if picks.index(2) == 0 {
                config.theme.name = Some(picks.of(&start).to_owned());
            }
            let mut editor = ThemeEditor::new();
            for step in 0..40 {
                let existing: Vec<String> = names(&config).into_iter().map(str::to_owned).collect();
                let mut anything: Vec<&str> = existing.iter().map(String::as_str).collect();
                anything.extend(["nord", "solarized-light"]);
                let target = picks.of(&anything).to_owned();
                match picks.index(6) {
                    0 => {
                        editor.duplicate(&mut draft(&mut config), &target);
                    }
                    1 | 2 => {
                        if config.custom_themes.get(&target).is_some() {
                            let before = shown(&config);
                            let text = picks.of(&typed);
                            editor.type_name(&mut draft(&mut config), &target, text);
                            assert_eq!(shown(&config), before, "seed {seed} step {step}");
                        }
                    }
                    3 => {
                        let dark = config.theme.effective_dark_name().to_owned();
                        // Refused while in use, which is as good here.
                        let _ = editor.delete(&mut draft(&mut config), &target);
                        assert_eq!(
                            config.theme.effective_dark_name(),
                            dark,
                            "seed {seed} step {step}"
                        );
                    }
                    4 => {
                        config.theme.name = None;
                        if picks.index(2) == 0 {
                            config.theme.dark_name = target;
                        } else {
                            config.theme.light_name = target;
                        }
                    }
                    _ => {
                        let other = picks.of(&anything);
                        config.presets.by_name.insert(
                            format!("p{}", picks.index(3)),
                            preset(Some(&target), Some(other)),
                        );
                    }
                }
                loads(&config);
            }
        }
    }

    // ── Saving ───────────────────────────────────────────────────────

    #[test]
    fn a_save_is_blocked_by_edited_text_that_is_refused_and_points_at_it() {
        let mut config = config(&["mine", "other"]);
        let mut editor = ThemeEditor::new();
        let mut status = None;
        editor.type_color(&mut config.custom_themes, "other", RED, "red");
        editor.select("mine");

        let message = editor.block_save(&mut draft(&mut config));

        assert_eq!(
            message.as_deref(),
            Some("Not saved. Theme \"other\": Red: Write a colour as \"#rrggbb\".")
        );
        assert_eq!(editor.selected(), Some("other"));
        assert_eq!(editor.take_focus(), EditorFocus::Box(ThemeBox::Color(RED)));
        status.clone_from(&message);
        editor.update_status(&config.custom_themes, &mut status);
        assert_eq!(status, message);

        // A second fault takes over the message, and then none is left.
        editor.type_name(&mut draft(&mut config), "mine", "");
        editor.update_status(&config.custom_themes, &mut status);
        assert_eq!(
            status.as_deref(),
            Some("Not saved. Theme \"mine\": A name must not be empty or only spaces.")
        );
        editor.type_name(&mut draft(&mut config), "mine", "mine");
        editor.type_color(&mut config.custom_themes, "other", RED, "#000000");
        editor.update_status(&config.custom_themes, &mut status);
        assert_eq!(status, None);
        assert_eq!(editor.block_save(&mut draft(&mut config)), None);
    }

    #[test]
    fn a_name_blocks_a_save_with_its_box_focused_and_other_messages_stay() {
        let mut config = config(&["mine"]);
        let mut editor = ThemeEditor::new();
        editor.type_name(&mut draft(&mut config), "mine", "nord");
        assert!(editor.block_save(&mut draft(&mut config)).is_some());
        assert_eq!(editor.take_focus(), EditorFocus::Box(ThemeBox::Name));

        let mut status = Some("Saved elsewhere.".to_owned());
        editor.update_status(&config.custom_themes, &mut status);

        assert_eq!(status.as_deref(), Some("Saved elsewhere."));
    }

    #[test]
    fn forgetting_drops_the_boxes_and_the_message_about_them() {
        let mut config = config(&["mine"]);
        let mut editor = ThemeEditor::new();
        editor.select("mine");
        editor.type_color(&mut config.custom_themes, "mine", RED, "red");
        let mut status = editor.block_save(&mut draft(&mut config));

        editor.forget(&mut status);

        assert_eq!(status, None);
        assert_eq!(editor.selected(), None);
        assert!(!editor.has_unresolved(&config.custom_themes));
        assert_eq!(editor.take_focus(), EditorFocus::Nothing);
        let mut other = Some("kept".to_owned());
        editor.forget(&mut other);
        assert_eq!(other.as_deref(), Some("kept"));
    }
}
