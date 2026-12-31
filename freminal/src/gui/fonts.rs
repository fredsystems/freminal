// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use egui::{self, FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

// -------------------------------------------------------------------------------------------------
//  Freminal Terminal – Unified Font Loader
//
//  Fallback order:
//
//      1. Bundled Primary Monospace Font (CaskaydiaCove Nerd Font), and the
//         bundled proportional fonts of the chrome (IBM Plex Sans, and
//         CaskaydiaCove Nerd Font Propo for its icons)
//      2. Bundled Nerd Symbols Fallback (same bundle or separate)
//      3. User-Selected Primary Font (from config; optional)
//      4. Emoji Fallback Font (best available from system)
//      5. LAST RESORT: minimal system fallback (optional, rare)
//
//  We DO NOT choose system monospace fonts as primary.
//  We DO NOT depend on OS defaults.
// -------------------------------------------------------------------------------------------------

use std::path::Path;

// Primary bundled font names
const PRIMARY_REGULAR: &str = "freminal-primary-regular";
const PRIMARY_BOLD: &str = "freminal-primary-bold";
const PRIMARY_ITALIC: &str = "freminal-primary-italic";
const PRIMARY_BOLD_ITALIC: &str = "freminal-primary-bold-italic";

/// The user's chosen font, when one is loaded.
const USER_PRIMARY: &str = "user-primary";

/// The bundled proportional face the chrome's own text is drawn in.
const CHROME_REGULAR: &str = "freminal-chrome-regular";

/// The bundled face the chrome's proportional text takes its icons from.
const CHROME_ICONS: &str = "freminal-chrome-icons";

/// Shared, immutable bytes of one font file.
///
/// Handed to egui as a [`FontData`] blob, so every [`FontDefinitions`] built
/// from the same resolved file points at one allocation and egui can compare
/// them by pointer instead of by content.
type FontBytes = Arc<Vec<u8>>;

/// A system font file together with the face inside it that was matched.
///
/// The face index travels with the bytes because a collection file (`.ttc`)
/// holds several faces and egui must be told which one to use.
#[derive(Clone)]
struct ResolvedFont {
    bytes: FontBytes,
    index: u32,
}

/// Prints the size and face index, never the file's bytes.
impl std::fmt::Debug for ResolvedFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedFont")
            .field("bytes", &format_args!("{} bytes", self.bytes.len()))
            .field("index", &self.index)
            .finish()
    }
}

impl ResolvedFont {
    fn font_data(&self) -> FontData {
        FontData::from_blob(self.bytes.clone(), self.index)
    }
}

/// Configuration for the terminal font stack.
///
/// Controls which font family is used as the primary face and which optional
/// fallback layers are enabled. It carries no font size: egui's font
/// definitions are the same at every size, which is what lets a size change
/// skip rebuilding them entirely.
///
/// # Example
///
/// ```rust
/// use freminal::gui::fonts::FontConfig;
///
/// let cfg = FontConfig {
///     user_font: Some("JetBrains Mono".to_string()),
///     enable_emoji_fallback: true,
///     enable_system_last_resort: false,
/// };
///
/// assert_eq!(cfg.user_font.as_deref(), Some("JetBrains Mono"));
/// ```
#[derive(Clone, Debug)]
pub struct FontConfig {
    /// Optional user-selected font family name or file path.
    ///
    /// When `Some`, this font is prepended to every terminal font family list,
    /// making it the primary face. When `None`, the bundled `CaskaydiaCove Nerd Font`
    /// is used as the primary font.
    pub user_font: Option<String>,
    /// Whether to search for a system emoji font and add it as a fallback.
    pub enable_emoji_fallback: bool,
    /// Whether to add a minimal last-resort system font as the final fallback.
    pub enable_system_last_resort: bool,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            user_font: None,
            enable_emoji_fallback: true,
            enable_system_last_resort: true,
        }
    }
}

// -------------------------------------------------------------------------------------------------
//  Public entry point: set up all fonts
// -------------------------------------------------------------------------------------------------

/// Initialise the egui font stack from `cfg` and register it with `ctx`.
///
/// Loads the bundled primary fonts, applies the optional user font override,
/// emoji fallback, and last-resort system fonts according to `cfg`. Registers
/// the resulting `FontDefinitions` with the egui context.
///
/// Returns what became of the user font, or `None` when `cfg` asks for none.
/// The definitions are registered either way (a font that did not load leaves
/// the bundled one primary); the outcome is how a caller learns that a later
/// attempt could do better.
#[must_use]
pub fn setup_font_files(ctx: &egui::Context, cfg: &FontConfig) -> Option<UserFontOutcome> {
    build_font_files(ctx, cfg, &FamilyResolver::system())
}

/// [`setup_font_files`] with the family-name lookup of the user font made by
/// `families` rather than always against the system database.
fn build_font_files(
    ctx: &egui::Context,
    cfg: &FontConfig,
    families: &FamilyResolver<'_>,
) -> Option<UserFontOutcome> {
    let mut defs = FontDefinitions::default();

    // 1. Load bundled primary font family (CaskaydiaCove Nerd)
    load_bundled_primary_fonts(&mut defs);
    load_bundled_chrome_font(&mut defs);

    // 2. Load bundled Nerd symbols fallback
    load_bundled_nerd_symbols(&mut defs);

    // 3. User-selected primary font override (optional)
    let user_font = cfg
        .user_font
        .as_deref()
        .map(|path_or_name| try_load_user_primary_font(path_or_name, &mut defs, families));

    // 4. Emoji fallback for egui *chrome*: the menu bar and the other chrome
    //    of a terminal window, and the separate Settings window (which has its
    //    own egui context and its own copy of these definitions), NOT the
    //    terminal grid, which is drawn by the swash/atlas pipeline in
    //    `font_manager`. This only helps chrome text render an emoji outline
    //    (COLR/CPAL or a monochrome fallback such as Symbola); egui's grayscale
    //    font atlas cannot display CBDT/CBLC bitmap color emoji.
    if cfg.enable_emoji_fallback {
        emoji_fonts::add_emoji_fallback(&mut defs);
    }

    // NOTE: the bundled Noto Color Emoji is deliberately NOT
    // registered into the egui chrome font stack. It is a CBDT/CBLC *bitmap*
    // color font with no glyph outlines, and egui (0.35, egui_glow) renders
    // from a grayscale outline atlas — it cannot display CBDT/CBLC glyphs, so
    // registering the 10 MB face here would add a per-window no-op. The bundled
    // floor lives in the terminal-side swash pipeline (`FontManager`), which
    // *can* render color bitmap emoji. See `load_bundled_emoji_font`.

    // 5. Last resort system fallback (disabled by default)
    if cfg.enable_system_last_resort {
        system_fallback::add_last_resort_system_fonts(&mut defs);
    }

    ctx.set_fonts(defs);
    user_font
}

/// What became of the user-selected font (a file path or a family name) when
/// the definitions were built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserFontOutcome {
    /// The font was read and registered as the primary face.
    Loaded,
    /// No installed font has that family name, and no file has that path. Asking
    /// again finds the same, so this is not worth retrying.
    NoSuchFamily,
    /// A file that should hold the font could not be read: the path, or the
    /// file of the face the family name matched. The same request can succeed
    /// later (a permission fixed, a drive mounted), so it is worth retrying.
    ReadFailed,
}

/// The user font egui draws with in this pass, if one is loaded.
///
/// egui takes new definitions, in new allocations, only when they differ from
/// the ones it holds, so a caller that keeps the value can tell by address
/// whether the typeface has changed since. A family name cannot: a font file
/// that could not be read keeps its name when it loads.
///
/// Only callable inside a pass, or after one.
#[must_use]
pub(crate) fn loaded_user_font(ctx: &egui::Context) -> Option<Arc<FontData>> {
    ctx.fonts(|fonts| fonts.definitions().font_data.get(USER_PRIMARY).cloned())
}

// -------------------------------------------------------------------------------------------------
//  Per-window owner of the chrome font definitions
// -------------------------------------------------------------------------------------------------

/// A window's egui chrome fonts: the family whose definitions are registered
/// with its egui context.
///
/// The definitions depend on the font family alone (see [`FontConfig`]), so
/// the owner is keyed by family: asking for the family already in place is a
/// no-op, which keeps a font-size change from rebuilding or re-registering
/// anything. The definitions themselves live in the egui context.
///
/// The owner keeps the [`FontConfig`] it builds from, so a rebuild for a new
/// family uses the same fallback flags as the first build. It also keeps what
/// became of the user font: a family whose file could not be read is asked for
/// again, even though the family is unchanged, because the next attempt may
/// succeed.
#[derive(Debug)]
pub struct ChromeFonts {
    config: FontConfig,
    user_font: Option<UserFontOutcome>,
    /// Font database and resolution memo used instead of the process-wide
    /// system ones, so a test does not depend on the fonts the host has
    /// installed.
    #[cfg(test)]
    test_families: Option<Box<TestFamilies>>,
}

/// Where a font consumer looks for installed fonts, so that a test can check
/// that a fixture does not read the host's.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FontSource {
    /// The fonts installed on the host.
    Host,
    /// A database that belongs to the test and starts out empty.
    Test,
}

impl ChromeFonts {
    /// Where this value looks up family names and fallbacks. It reports how
    /// the value was built, so it says [`FontSource::Host`] even on a host with
    /// no fonts installed.
    #[cfg(test)]
    pub(crate) const fn font_source(&self) -> FontSource {
        if self.test_families.is_some() {
            FontSource::Test
        } else {
            FontSource::Host
        }
    }

    /// Build and register the chrome fonts for `family` (`None` is the
    /// bundled default).
    #[must_use]
    pub fn new(ctx: &egui::Context, family: Option<&str>) -> Self {
        Self::with_config(
            ctx,
            FontConfig {
                user_font: family.map(str::to_owned),
                ..FontConfig::default()
            },
        )
    }

    /// [`Self::new`] with the emoji and last-resort system fallbacks off, for
    /// tests that do not need them.
    ///
    /// Those two fallbacks are what read the installed system fonts, so with
    /// them off nothing is read from the system database. A `family` that is
    /// not a file path (now or in a later [`Self::update`]) is looked up in an
    /// empty font database that belongs to this value, so it matches no
    /// installed font whatever the host has.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn without_system_fonts(ctx: &egui::Context, family: Option<&str>) -> Self {
        let test_families = Some(Box::default());
        let config = FontConfig {
            user_font: family.map(str::to_owned),
            enable_emoji_fallback: false,
            enable_system_last_resort: false,
        };
        let user_font = build_font_files(ctx, &config, &Self::resolver(test_families.as_deref()));
        Self {
            config,
            user_font,
            test_families,
        }
    }

    /// Register the definitions `config` describes and keep it for rebuilds.
    fn with_config(ctx: &egui::Context, config: FontConfig) -> Self {
        let user_font = setup_font_files(ctx, &config);
        Self {
            config,
            user_font,
            #[cfg(test)]
            test_families: None,
        }
    }

    /// Rebuild the definitions from the current config, resolving family names
    /// the way this value was built to.
    fn rebuild(&self, ctx: &egui::Context) -> Option<UserFontOutcome> {
        #[cfg(test)]
        {
            build_font_files(
                ctx,
                &self.config,
                &Self::resolver(self.test_families.as_deref()),
            )
        }
        #[cfg(not(test))]
        {
            setup_font_files(ctx, &self.config)
        }
    }

    /// The resolver over `test` when there is one, else the system's.
    #[cfg(test)]
    fn resolver(test: Option<&TestFamilies>) -> FamilyResolver<'_> {
        test.map_or_else(FamilyResolver::system, TestFamilies::resolver)
    }

    /// Whether [`Self::update`] with `family` would rebuild the definitions:
    /// the family differs from the current one, or it is the same and its font
    /// could not be read last time. A family that loaded, or that no font
    /// matches, is not rebuilt: rebuilding is expensive and a config change
    /// that leaves the family alone must not pay for it.
    #[must_use]
    pub fn needs_update(&self, family: Option<&str>) -> bool {
        self.family() != family || self.user_font == Some(UserFontOutcome::ReadFailed)
    }

    /// Bring the chrome fonts in line with `family`, rebuilding and
    /// registering them only when [`Self::needs_update`] says so.
    pub fn update(&mut self, ctx: &egui::Context, family: Option<&str>) {
        if !self.needs_update(family) {
            return;
        }
        self.config.user_font = family.map(str::to_owned);
        self.user_font = self.rebuild(ctx);
    }

    /// The family the current definitions were built for.
    #[must_use]
    pub fn family(&self) -> Option<&str> {
        self.config.user_font.as_deref()
    }
}

/// Whether a window's chrome fonts are to be compared with the config again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FontCheck {
    /// The config changed or a font preview settled, so they are.
    Due,
    /// Nothing has happened since they were last compared.
    Done,
}

/// The Settings window's chrome fonts, and whether they are to be checked.
///
/// The terminal windows keep that flag on their widgets; the Settings window
/// has no widget, so it is kept here.
#[derive(Debug)]
pub(crate) struct SettingsFonts {
    fonts: ChromeFonts,
    check: FontCheck,
}

impl SettingsFonts {
    /// Fonts just registered, so no check is due.
    pub(crate) const fn new(fonts: ChromeFonts) -> Self {
        Self {
            fonts,
            check: FontCheck::Done,
        }
    }

    /// [`ChromeFonts::font_source`] of the fonts held.
    #[cfg(test)]
    pub(crate) const fn font_source(&self) -> FontSource {
        self.fonts.font_source()
    }

    /// Have the next [`Self::refresh`] compare the fonts with the config.
    pub(crate) const fn mark_due(&mut self) {
        self.check = FontCheck::Due;
    }

    /// Bring the fonts in line with `family`, and ask for a repaint of `ctx`
    /// if that rebuilt them.
    pub(crate) fn refresh(&mut self, ctx: &egui::Context, family: Option<&str>) {
        let check = std::mem::replace(&mut self.check, FontCheck::Done);
        // A font whose file could not be read reports `needs_update` for as
        // long as it is chosen, so it is tried again only when a check is due,
        // as in the terminal windows. Asking every frame would read the file,
        // and wake the window, on every frame.
        if check == FontCheck::Done && self.fonts.family() == family {
            return;
        }
        if self.fonts.needs_update(family) {
            self.fonts.update(ctx, family);
            // This pass is already laid out in the old fonts, and nothing else
            // wakes the window when a preview settles.
            ctx.request_repaint();
        }
    }
}

// -------------------------------------------------------------------------------------------------
//  Process-wide system font resolution
// -------------------------------------------------------------------------------------------------
//
//  Scanning the system font directories costs on the order of 150 ms and reading
//  a candidate file costs more, so each is done at most once per process and the
//  result is shared by every window and every definitions rebuild.

/// The system font database, scanned on first use and shared afterwards.
static SYSTEM_FONT_DB: LazyLock<fontdb::Database> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db
});

/// Family-name resolutions made against [`SYSTEM_FONT_DB`].
static NAMED_FAMILIES: LazyLock<FamilyCache> = LazyLock::new(FamilyCache::default);

/// Where a user-font family name is looked up: a font database and the memo of
/// its latest resolution.
struct FamilyResolver<'a> {
    db: &'a fontdb::Database,
    cache: &'a FamilyCache,
}

impl FamilyResolver<'_> {
    /// The process-wide system database and its memo.
    fn system() -> Self {
        Self {
            db: &SYSTEM_FONT_DB,
            cache: &NAMED_FAMILIES,
        }
    }

    fn resolve(&self, name: &str) -> FamilyLookup {
        self.cache.resolve(self.db, name)
    }
}

/// An empty font database and its own memo, for tests that must not see the
/// host's installed fonts.
#[cfg(test)]
#[derive(Debug, Default)]
struct TestFamilies {
    db: fontdb::Database,
    cache: FamilyCache,
}

#[cfg(test)]
impl TestFamilies {
    fn resolver(&self) -> FamilyResolver<'_> {
        FamilyResolver {
            db: &self.db,
            cache: &self.cache,
        }
    }
}

/// Memo of the most recent user-font family resolution: the name and the
/// face it matched.
///
/// Only the latest name is kept, so browsing many families in the Settings
/// preview does not retain every file read; repeated requests for the same
/// name (a rebuild, or another window) reuse the one read. A name that matched
/// no face is remembered too, so a missing family is not searched for again
/// either. A name whose file could not be read is not: the failure is about the
/// file, not the name, so the next request reads it again.
#[derive(Debug, Default)]
struct FamilyCache {
    latest: Mutex<Option<(String, Option<ResolvedFont>)>>,
}

/// What looking a family name up in the system font database found.
enum FamilyLookup {
    /// A face matched and its file was read.
    Found(ResolvedFont),
    /// No face matched the name.
    NoMatch,
    /// Faces matched but none of their files could be read.
    ReadFailed,
}

impl FamilyCache {
    /// The system face matching `name` in `db`, reading the file only when
    /// `name` is not the one resolved last.
    fn resolve(&self, db: &fontdb::Database, name: &str) -> FamilyLookup {
        // The lock is deliberately held across the file read: concurrent
        // requests for the same name (several windows) then read it once.
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, resolved)) = latest.as_ref()
            && known == name
        {
            return resolved
                .clone()
                .map_or(FamilyLookup::NoMatch, FamilyLookup::Found);
        }
        let lookup = find_system_font_by_name(db, name);
        match &lookup {
            FamilyLookup::Found(font) => *latest = Some((name.to_owned(), Some(font.clone()))),
            FamilyLookup::NoMatch => *latest = Some((name.to_owned(), None)),
            FamilyLookup::ReadFailed => {}
        }
        lookup
    }
}

// -------------------------------------------------------------------------------------------------
// 1. Bundled primary font family
// -------------------------------------------------------------------------------------------------

fn load_bundled_primary_fonts(defs: &mut FontDefinitions) {
    defs.font_data.insert(
        PRIMARY_REGULAR.to_owned(),
        FontData::from_static(include_bytes!(
            "../../../res/CaskaydiaCoveNerdFont-Regular.ttf"
        ))
        .into(),
    );

    defs.font_data.insert(
        PRIMARY_BOLD.to_owned(),
        FontData::from_static(include_bytes!(
            "../../../res/CaskaydiaCoveNerdFont-Bold.ttf"
        ))
        .into(),
    );

    defs.font_data.insert(
        PRIMARY_ITALIC.to_owned(),
        FontData::from_static(include_bytes!(
            "../../../res/CaskaydiaCoveNerdFont-Italic.ttf"
        ))
        .into(),
    );

    defs.font_data.insert(
        PRIMARY_BOLD_ITALIC.to_owned(),
        FontData::from_static(include_bytes!(
            "../../../res/CaskaydiaCoveNerdFont-BoldItalic.ttf"
        ))
        .into(),
    );

    // Add to terminal families
    defs.families.insert(
        FontFamily::Name(PRIMARY_REGULAR.into()),
        vec![PRIMARY_REGULAR.into()],
    );
    defs.families.insert(
        FontFamily::Name(PRIMARY_BOLD.into()),
        vec![PRIMARY_BOLD.into()],
    );
    defs.families.insert(
        FontFamily::Name(PRIMARY_ITALIC.into()),
        vec![PRIMARY_ITALIC.into()],
    );
    defs.families.insert(
        FontFamily::Name(PRIMARY_BOLD_ITALIC.into()),
        vec![PRIMARY_BOLD_ITALIC.into()],
    );

    // Monospace = primary regular
    let mono = defs.families.entry(FontFamily::Monospace).or_default();
    mono.insert(0, PRIMARY_REGULAR.to_owned());

    info!("Loaded bundled Freminal primary monospace font");
}

/// Put the bundled proportional face first in the proportional family.
///
/// Behind it, for the characters it does not have, are egui's own faces and
/// then the proportional variant of the bundled terminal face, which has the
/// Nerd Font icons and braille patterns that programs put in their titles. The
/// user's terminal font is never put in this family: the chrome's proportional
/// text does not follow it.
///
/// The terminal face itself will not do for the icons. It advances every
/// character by one cell, and most of its icons are drawn wider than that, so
/// they cover the space after them. The proportional variant advances an icon
/// by its own width. The monospace family has the same overhang, and only looks
/// right because its space is a whole cell wide.
fn load_bundled_chrome_font(defs: &mut FontDefinitions) {
    defs.font_data.insert(
        CHROME_REGULAR.to_owned(),
        FontData::from_static(include_bytes!("../../../res/IBMPlexSans-Regular.ttf")).into(),
    );
    defs.font_data.insert(
        CHROME_ICONS.to_owned(),
        FontData::from_static(include_bytes!(
            "../../../res/CaskaydiaCoveNerdFontPropo-Regular.ttf"
        ))
        .into(),
    );
    let faces = defs.families.entry(FontFamily::Proportional).or_default();
    faces.insert(0, CHROME_REGULAR.to_owned());
    faces.push(CHROME_ICONS.to_owned());
}

// The bundled Noto Color Emoji floor is applied on the terminal
// (swash) side in `font_manager::discover_emoji_face`, not here — egui's
// grayscale atlas cannot render its CBDT/CBLC bitmap glyphs. See the note in
// `setup_font_files`.

// -------------------------------------------------------------------------------------------------
// 2. Bundled Nerd Symbols (fallback)
// -------------------------------------------------------------------------------------------------
// NOTE: Emoji fonts are loaded from the system fallback chain (step 4 in setup_font_files).
// Bundling an emoji font would increase binary size; deferred as a quality-of-life improvement.
const fn load_bundled_nerd_symbols(_defs: &mut FontDefinitions) {
    // If you have a separate Nerd symbols file, load it here.
    // If CaskaydiaCove Nerd Font already includes full symbols, you can comment this out.

    // Example (uncomment if you ship a standalone symbols font):

    //defs.font_data.insert(
    //     NERD_SYMBOLS.to_owned(),
    //     FontData::from_static(include_bytes!("../../../res/NerdSymbols-Regular.ttf")).into(),
    //);

    // Add fallback for all families
    // add_fallback_to_every_family(defs, NERD_SYMBOLS);

    //info!("Added bundled Nerd symbols fallback");
}

// -------------------------------------------------------------------------------------------------
// 3. User-selected primary font
// -------------------------------------------------------------------------------------------------

fn try_load_user_primary_font(
    path_or_name: &str,
    defs: &mut FontDefinitions,
    families: &FamilyResolver<'_>,
) -> UserFontOutcome {
    // CASE 1: File path
    let path = Path::new(path_or_name);
    let mut path_read_failed = false;
    if path.exists() && path.is_file() {
        match std::fs::read(path) {
            // A single explicit file is cheap to read, so unlike a family name
            // it is read on every rebuild rather than cached.
            Ok(bytes) => {
                defs.font_data
                    .insert(USER_PRIMARY.into(), FontData::from_owned(bytes).into());
                insert_user_primary_into_families(defs, USER_PRIMARY);
                info!(
                    "Loaded user-selected primary font from path: {}",
                    path.display()
                );
                return UserFontOutcome::Loaded;
            }
            Err(err) => {
                warn!("Failed to read user font '{}': {}", path_or_name, err);
                path_read_failed = true;
            }
        }
    }

    // CASE 2: System font family name
    match families.resolve(path_or_name) {
        FamilyLookup::Found(font) => {
            defs.font_data
                .insert(USER_PRIMARY.into(), font.font_data().into());
            insert_user_primary_into_families(defs, USER_PRIMARY);
            info!(
                "Loaded user-selected primary font by name '{}'",
                path_or_name
            );
            UserFontOutcome::Loaded
        }
        FamilyLookup::ReadFailed => UserFontOutcome::ReadFailed,
        FamilyLookup::NoMatch if path_read_failed => UserFontOutcome::ReadFailed,
        FamilyLookup::NoMatch => UserFontOutcome::NoSuchFamily,
    }
}

fn find_system_font_by_name(db: &fontdb::Database, name: &str) -> FamilyLookup {
    let lower_name = name.to_lowercase();
    let stripped_name: String = lower_name.chars().filter(|c| !c.is_whitespace()).collect();

    // Whether a matching face's file could not be read: if no later matching
    // face reads, the lookup failed rather than found nothing.
    let mut read_failed = false;

    // Match family name: exact case-insensitive, substring, or
    // whitespace-stripped comparison (handles "Caskaydia Cove" vs
    // "CaskaydiaCove" style naming variations).
    for face in db.faces() {
        let matches = face.families.iter().any(|fam| {
            fam.0.eq_ignore_ascii_case(name)
                || fam.0.to_lowercase().contains(&lower_name)
                || fam
                    .0
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
                    .eq_ignore_ascii_case(&stripped_name)
        });

        if !matches {
            continue;
        }

        // Load from file
        if let fontdb::Source::File(path) = &face.source {
            match std::fs::read(path) {
                Ok(bytes) => {
                    return FamilyLookup::Found(ResolvedFont {
                        bytes: Arc::new(bytes),
                        index: face.index,
                    });
                }
                Err(err) => {
                    warn!(
                        "Failed to read system font '{}' for family '{}': {}",
                        path.display(),
                        name,
                        err
                    );
                    read_failed = true;
                }
            }
        }
    }

    if read_failed {
        FamilyLookup::ReadFailed
    } else {
        FamilyLookup::NoMatch
    }
}

fn insert_user_primary_into_families(defs: &mut FontDefinitions, name: &str) {
    let families = [
        FontFamily::Monospace,
        FontFamily::Name(PRIMARY_REGULAR.into()),
        FontFamily::Name(PRIMARY_BOLD.into()),
        FontFamily::Name(PRIMARY_ITALIC.into()),
        FontFamily::Name(PRIMARY_BOLD_ITALIC.into()),
    ];

    for fam in families {
        if let Some(list) = defs.families.get_mut(&fam) {
            list.insert(0, name.to_owned());
        }
    }

    info!("Inserted user primary font into terminal families");
}

// -------------------------------------------------------------------------------------------------
// Shared fallback insertion
// -------------------------------------------------------------------------------------------------

/// Put the font `name` last in every family: the terminal's, and the
/// proportional one of the chrome.
fn add_fallback_to_every_family(defs: &mut FontDefinitions, name: &str) {
    let families = [
        FontFamily::Proportional,
        FontFamily::Monospace,
        FontFamily::Name(PRIMARY_REGULAR.into()),
        FontFamily::Name(PRIMARY_BOLD.into()),
        FontFamily::Name(PRIMARY_ITALIC.into()),
        FontFamily::Name(PRIMARY_BOLD_ITALIC.into()),
    ];

    for fam in families {
        if let Some(list) = defs.families.get_mut(&fam)
            && !list.contains(&name.to_owned())
        {
            list.push(name.to_owned());
        }
    }
}

// -------------------------------------------------------------------------------------------------
// 4. Emoji fallback (prioritized system fonts)
// -------------------------------------------------------------------------------------------------

mod emoji_fonts {
    use super::{FontDefinitions, ResolvedFont, SYSTEM_FONT_DB};
    use conv2::ValueFrom;
    use fontdb::{Database, Source};
    use std::sync::{Arc, OnceLock};

    const CANDIDATES: &[&str] = &[
        "Apple Color Emoji",
        "Noto Color Emoji",
        "Segoe UI Emoji",
        "Twemoji",
        "Emoji One",
        "OpenMoji",
        "Emoji",
        "Symbola",
    ];

    /// Add a system emoji font as a chrome-text fallback.
    ///
    /// This is the **egui chrome** path: the menu bar and the other chrome of a
    /// terminal window, and the separate Settings window (which has its own
    /// egui context and its own copy of these definitions), NOT the terminal
    /// grid. It deliberately does NOT reuse the terminal-side emoji face (the
    /// bundled Noto Color Emoji, always used): egui's
    /// grayscale atlas cannot render color (COLR/CPAL, CBDT/CBLC, sbix) glyphs
    /// — it locks glyph ownership by cmap and renders a color-only glyph as
    /// blank — so for chrome a monochrome-renderable emoji/symbol face (e.g.
    /// `Symbola`) is actually the *useful* choice, while a color-only font
    /// would render blank. `find_candidate` enforces this: it actively SKIPS
    /// any face carrying color glyph tables, regardless of where it sits in
    /// the name-priority list below, so only a face egui can actually
    /// rasterize is ever returned. The name list is therefore a priority
    /// order among monochrome-capable candidates; the color-only entries
    /// (Apple/Noto/Segoe UI Emoji, etc.) are harmless no-ops on this path —
    /// kept for documentation of intent and in case a monochrome variant of
    /// one is ever installed under the same family name — and the two paths
    /// (chrome vs. terminal grid) intentionally differ.
    ///
    /// The face is chosen once per process; later calls reuse that choice and
    /// its bytes.
    pub fn add_emoji_fallback(defs: &mut FontDefinitions) {
        static CHOICE: OnceLock<Option<(String, ResolvedFont)>> = OnceLock::new();

        if let Some((name, font)) = CHOICE.get_or_init(|| choose_emoji_font(&SYSTEM_FONT_DB)) {
            defs.font_data.insert(name.clone(), font.font_data().into());
            super::add_fallback_to_every_family(defs, name);
            info!("Emoji fallback: using {}", name);
        } else {
            warn!("Emoji fallback: no suitable emoji font found");
        }
    }

    fn choose_emoji_font(db: &Database) -> Option<(String, ResolvedFont)> {
        CANDIDATES
            .iter()
            .find_map(|candidate| find_candidate(db, candidate))
    }

    /// Whether the face at `index` within `bytes` carries color glyph tables
    /// (`COLR`/`CPAL` vector palettes or `CBDT`/`CBLC`/`sbix` bitmap strikes).
    ///
    /// egui's chrome text atlas is grayscale-only and cannot rasterize these
    /// glyphs, so a face for which this returns `true` must be skipped by
    /// `find_candidate` rather than handed to egui. A face that swash cannot
    /// parse at all is treated as unusable — this returns `true` for it too,
    /// so `find_candidate` skips it (fail closed).
    fn is_color_font(bytes: &[u8], index: u32) -> bool {
        let index = usize::value_from(index).unwrap_or(0);
        let Some(font_ref) = swash::FontRef::from_index(bytes, index) else {
            return true;
        };
        font_ref.color_palettes().next().is_some() || font_ref.color_strikes().next().is_some()
    }

    fn find_candidate(db: &Database, target: &str) -> Option<(String, ResolvedFont)> {
        let target_lower = target.to_lowercase();
        for face in db.faces() {
            let matches = face
                .families
                .iter()
                .any(|fam| fam.0.to_lowercase().contains(&target_lower));

            if !matches {
                continue;
            }

            if let Source::File(path) = &face.source
                && path.exists()
                && let Ok(bytes) = std::fs::read(path)
            {
                // egui's chrome atlas can't render color glyphs (COLR/CPAL,
                // CBDT/CBLC, sbix) — skip a color-only face and keep looking,
                // even though its name matched, so a color emoji font
                // installed alongside (or instead of) a monochrome one
                // doesn't win by name priority and render blank.
                if is_color_font(&bytes, face.index) {
                    continue;
                }

                let key = format!("emoji-{}", target.replace(' ', "_"));
                let font = ResolvedFont {
                    bytes: Arc::new(bytes),
                    index: face.index,
                };
                return Some((key, font));
            }
        }

        None
    }

    #[cfg(test)]
    mod tests {
        use super::{find_candidate, is_color_font};
        use crate::gui::fonts::tests::database_with_collection;

        static NOTO_COLOR_EMOJI: &[u8] = include_bytes!("../../../res/NotoColorEmoji.ttf");
        static CASKAYDIA_REGULAR: &[u8] =
            include_bytes!("../../../res/CaskaydiaCoveNerdFont-Regular.ttf");

        #[test]
        fn candidate_in_a_collection_keeps_its_face_index() {
            let (_dir, db) = database_with_collection(&[NOTO_COLOR_EMOJI, CASKAYDIA_REGULAR]);

            let (_key, font) =
                find_candidate(&db, "caskaydia").expect("the monochrome second face is chosen");
            assert_eq!(font.index, 1, "the matched face is face 1, not face 0");
            assert_eq!(font.font_data().index, 1, "egui must be told face 1");

            assert!(
                find_candidate(&db, "noto color emoji").is_none(),
                "the colour face 0 is still skipped"
            );
        }

        #[test]
        fn color_emoji_font_is_detected_as_color() {
            assert!(
                is_color_font(NOTO_COLOR_EMOJI, 0),
                "bundled Noto Color Emoji carries color glyph tables and must \
                 be detected as a color font"
            );
        }

        #[test]
        fn monochrome_font_is_not_detected_as_color() {
            assert!(
                !is_color_font(CASKAYDIA_REGULAR, 0),
                "CaskaydiaCove Nerd Font is a monochrome text font and must \
                 not be misdetected as a color font"
            );
        }
    }
}

// -------------------------------------------------------------------------------------------------
// 5. Minimal last resort fallback (system fonts)
// -------------------------------------------------------------------------------------------------

mod system_fallback {
    use super::{FontBytes, FontData, FontDefinitions};
    use std::sync::{Arc, OnceLock};

    /// Add the last-resort faces that exist on this machine. The files are read
    /// once per process; later calls reuse the same bytes.
    pub fn add_last_resort_system_fonts(defs: &mut FontDefinitions) {
        static FONTS: OnceLock<Vec<(String, FontBytes)>> = OnceLock::new();

        for (key, bytes) in FONTS.get_or_init(read_last_resort_fonts) {
            defs.font_data
                .insert(key.clone(), FontData::from_blob(bytes.clone(), 0).into());
            super::add_fallback_to_every_family(defs, key);
        }

        tracing::info!("Added safe fallback fonts");
    }

    fn read_last_resort_fonts() -> Vec<(String, FontBytes)> {
        let safe_fonts = [
            "/System/Library/Fonts/Apple Color Emoji.ttc", // macOS
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",    // Linux
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", // generic fallback
        ];

        let mut fonts = Vec::new();
        for path in safe_fonts
            .iter()
            .filter(|p| std::path::Path::new(p).exists())
        {
            match std::fs::read(path) {
                Ok(bytes) => {
                    let key = format!("fallback-{}", path.replace('/', "_"));
                    fonts.push((key, Arc::new(bytes)));
                }
                Err(err) => {
                    tracing::warn!("Failed to load fallback font {}: {}", path, err);
                }
            }
        }
        fonts
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CHROME_ICONS, CHROME_REGULAR, ChromeFonts, FamilyCache, FamilyLookup, ResolvedFont,
        UserFontOutcome, add_fallback_to_every_family,
    };
    use std::sync::Arc;

    const BUNDLED_REGULAR: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Regular.ttf");
    const NOTO_COLOR_EMOJI: &[u8] = include_bytes!("../../../res/NotoColorEmoji.ttf");

    /// A TrueType Collection holding `fonts` as faces 0, 1, ... in order.
    ///
    /// Each font's table directory is copied in whole and its table offsets
    /// (absolute within a file) are shifted to where the font now sits.
    pub(super) fn collection_of(fonts: &[&[u8]]) -> Vec<u8> {
        let to_u32 = |n: usize| u32::try_from(n).expect("test font offsets fit in u32");
        let header_len = 12 + 4 * fonts.len();
        let mut body: Vec<u8> = Vec::new();
        let mut offsets = Vec::new();
        for font in fonts {
            while !body.len().is_multiple_of(4) {
                body.push(0);
            }
            let base = to_u32(header_len + body.len());
            offsets.push(base);
            let start = body.len();
            body.extend_from_slice(font);
            let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
            for table in 0..tables {
                let at = start + 12 + 16 * table + 8;
                let shifted =
                    u32::from_be_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]) + base;
                body[at..at + 4].copy_from_slice(&shifted.to_be_bytes());
            }
        }
        let mut out = b"ttcf".to_vec();
        out.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
        out.extend_from_slice(&to_u32(fonts.len()).to_be_bytes());
        for offset in offsets {
            out.extend_from_slice(&offset.to_be_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    /// A database loaded from a temporary collection of `fonts`, with the
    /// directory guard that keeps the file alive.
    pub(super) fn database_with_collection(
        fonts: &[&[u8]],
    ) -> (tempfile::TempDir, fontdb::Database) {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Collection.ttc");
        std::fs::write(&path, collection_of(fonts)).expect("write temp collection");
        let mut db = fontdb::Database::new();
        db.load_font_file(&path).expect("load temp collection");
        (dir, db)
    }

    /// A database holding one face loaded from a temporary copy of the bundled
    /// regular font, the family name the database knows it by, and the copy's
    /// path. The directory lives as long as the returned guard.
    fn database_with_temp_font() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        fontdb::Database,
        String,
    ) {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Bundled.ttf");
        std::fs::write(&path, BUNDLED_REGULAR).expect("write temp font");

        let mut db = fontdb::Database::new();
        db.load_font_file(&path).expect("load temp font");
        let family = db
            .faces()
            .next()
            .and_then(|face| face.families.first())
            .map(|(name, _)| name.clone())
            .expect("the bundled face names a family");
        (dir, path, db, family)
    }

    /// Like [`database_with_temp_font`], but for the bundled Noto Color Emoji,
    /// so its family differs from the Caskaydia one.
    fn database_with_second_family() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        fontdb::Database,
        String,
    ) {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Other.ttf");
        std::fs::write(&path, NOTO_COLOR_EMOJI).expect("write temp font");
        let mut db = fontdb::Database::new();
        db.load_font_file(&path).expect("load temp font");
        let family = db
            .faces()
            .next()
            .and_then(|face| face.families.first())
            .map(|(name, _)| name.clone())
            .expect("the face names a family");
        (dir, path, db, family)
    }

    impl FamilyLookup {
        /// The font a lookup found; panics (with `what`) for any other outcome.
        fn found(self, what: &str) -> ResolvedFont {
            match self {
                Self::Found(font) => font,
                Self::NoMatch => panic!("{what}: no face matched"),
                Self::ReadFailed => panic!("{what}: the file could not be read"),
            }
        }
    }

    #[test]
    fn family_is_read_from_disk_once_and_the_bytes_are_shared() {
        let (_dir, path, db, family) = database_with_temp_font();
        let cache = FamilyCache::default();

        let first = cache
            .resolve(&db, &family)
            .found("the family resolves while its file exists");
        assert_eq!(first.bytes.as_slice(), BUNDLED_REGULAR);

        std::fs::remove_file(&path).expect("remove temp font");
        let second = cache
            .resolve(&db, &family)
            .found("the cached family still resolves after its file is gone");
        assert!(
            Arc::ptr_eq(&first.bytes, &second.bytes),
            "a repeat resolution must reuse the first read's bytes"
        );

        assert!(
            matches!(
                FamilyCache::default().resolve(&db, &family),
                FamilyLookup::ReadFailed
            ),
            "an uncached resolution has to read the file, which is gone"
        );
    }

    #[test]
    fn only_the_most_recent_family_is_retained() {
        let (_dir_a, path_a, db_a, family_a) = database_with_temp_font();
        let (_dir_b, _path_b, db_b, family_b) = database_with_second_family();
        let cache = FamilyCache::default();

        let a = cache.resolve(&db_a, &family_a).found("A resolves");
        let b = cache.resolve(&db_b, &family_b).found("B resolves");
        let b_again = cache.resolve(&db_b, &family_b).found("B repeats");
        assert!(
            Arc::ptr_eq(&b.bytes, &b_again.bytes),
            "the latest family is reused, not re-read"
        );
        assert!(!Arc::ptr_eq(&a.bytes, &b.bytes));

        std::fs::remove_file(&path_a).expect("remove A's file");
        assert!(
            matches!(cache.resolve(&db_a, &family_a), FamilyLookup::ReadFailed),
            "A was evicted by B, so resolving it again must read its (now missing) file"
        );
    }

    #[test]
    fn a_family_in_a_collection_keeps_its_face_index() {
        let (_dir, db) = database_with_collection(&[BUNDLED_REGULAR, NOTO_COLOR_EMOJI]);
        let indices: Vec<u32> = db.faces().map(|face| face.index).collect();
        assert_eq!(indices, [0, 1], "the collection must load as two faces");

        let font = FamilyCache::default()
            .resolve(&db, "Noto Color Emoji")
            .found("the second face's family resolves");

        assert_eq!(font.index, 1, "the matched face is face 1, not face 0");
        assert_eq!(font.font_data().index, 1, "egui must be told face 1");
    }

    #[test]
    fn unknown_family_resolves_to_none_and_is_remembered() {
        let (_dir, _path, db, family) = database_with_temp_font();
        let cache = FamilyCache::default();

        assert!(matches!(
            cache.resolve(&fontdb::Database::new(), &family),
            FamilyLookup::NoMatch
        ));
        assert!(
            matches!(cache.resolve(&db, &family), FamilyLookup::NoMatch),
            "a miss must be cached rather than searched for again"
        );
    }

    #[test]
    fn a_read_failure_is_not_cached_and_the_next_resolution_reads_again() {
        let (_dir, path, db, family) = database_with_temp_font();
        let cache = FamilyCache::default();
        let bytes = std::fs::read(&path).expect("read temp font");
        std::fs::remove_file(&path).expect("remove temp font");

        assert!(
            matches!(cache.resolve(&db, &family), FamilyLookup::ReadFailed),
            "a matching face whose file is gone is a read failure, not a missing family"
        );

        // The file comes back (a drive mounted, a permission fixed).
        std::fs::write(&path, &bytes).expect("restore temp font");
        let font = cache
            .resolve(&db, &family)
            .found("the failure must not have been remembered");
        assert_eq!(font.bytes.as_slice(), BUNDLED_REGULAR);
    }

    /// What egui has registered after running a headless pass, which is when
    /// pending font changes take effect.
    fn registered_fonts(ctx: &egui::Context) -> egui::FontDefinitions {
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        // The pass is only run to apply pending font changes; nothing paints it.
        output.textures_delta.clear();
        ctx.fonts(|fonts| fonts.definitions().clone())
    }

    /// Register definitions carrying an extra `marker` face, standing in for
    /// anything else that has put its own fonts into the context.
    fn register_marker(ctx: &egui::Context) {
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "marker".to_owned(),
            egui::FontData::from_static(BUNDLED_REGULAR).into(),
        );
        ctx.set_fonts(defs);
        assert!(registered_fonts(ctx).font_data.contains_key("marker"));
    }

    #[test]
    fn proportional_text_is_drawn_in_the_bundled_chrome_face_with_fallbacks_behind_it() {
        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
        let defs = registered_fonts(&ctx);

        let faces = &defs.families[&egui::FontFamily::Proportional];
        assert_eq!(faces[0], CHROME_REGULAR);
        let eguis = &egui::FontDefinitions::default().families[&egui::FontFamily::Proportional];
        assert_eq!(&faces[1..=eguis.len()], eguis.as_slice());
        assert_eq!(&faces[eguis.len() + 1..], [CHROME_ICONS]);

        // The first face with a character is the one it is drawn in, and this
        // one has all of printable ASCII.
        let data = &defs.font_data[CHROME_REGULAR];
        let face = swash::FontRef::from_index(data.font.as_ref().as_ref(), 0).expect("a font");
        for character in ' '..='~' {
            assert_ne!(face.charmap().map(character), 0, "{character:?}");
        }
    }

    #[test]
    fn icons_and_spinners_a_program_puts_in_its_title_have_a_glyph_in_both_families() {
        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
        registered_fonts(&ctx);
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let font = egui::FontId::new(13.0, family);
            // A folder, a branch, a braille spinner frame and a check mark.
            for character in ['\u{f07b}', '\u{e0a0}', '\u{280b}', '\u{2713}'] {
                assert!(
                    ctx.fonts_mut(|fonts| fonts.has_glyph(&font, character)),
                    "{:?} has no {character:?}",
                    font.family
                );
            }
        }
    }

    /// The room between what is drawn of `icon` and what is drawn of the word
    /// after it, in points, with one space between them. `None` if the face
    /// draws nothing for the icon.
    fn room_after(ctx: &egui::Context, font: &egui::FontId, icon: char) -> Option<f32> {
        let galley = ctx.fonts_mut(|fonts| {
            fonts.has_glyph(font, icon).then(|| {
                fonts.layout_no_wrap(format!("{icon} src"), font.clone(), egui::Color32::WHITE)
            })
        })?;
        let glyphs = &galley.rows.first()?.glyphs;
        let (icon, word) = (glyphs.first()?, glyphs.get(2)?);
        let icon_end = icon.pos.x + icon.uv_rect.offset.x + icon.uv_rect.size.x;
        (icon.uv_rect.size.x > 0.0).then_some(word.pos.x + word.uv_rect.offset.x - icon_end)
    }

    /// Every icon `family` draws leaves at least `least_room` points before
    /// the word after it.
    fn assert_room_after_every_icon(family: &egui::FontFamily, least_room: f32) {
        // The private-use ranges Nerd Fonts puts its icons in.
        let icons = (0xe000..=0xf8ff_u32).chain(0xf_0000..=0xf_2000);
        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
        registered_fonts(&ctx);
        let font = egui::FontId::new(13.0, family.clone());

        let rooms: Vec<(char, f32)> = icons
            .filter_map(char::from_u32)
            .filter_map(|icon| Some((icon, room_after(&ctx, &font, icon)?)))
            .collect();
        assert!(rooms.len() > 9000, "setup: {} icons", rooms.len());
        let covered: Vec<_> = rooms
            .iter()
            .filter(|(_, room)| *room < least_room)
            .collect();
        assert!(
            covered.is_empty(),
            "{family:?}: {} of {} icons reach the next word: {:?}",
            covered.len(),
            rooms.len(),
            covered.iter().take(5).collect::<Vec<_>>()
        );
    }

    #[test]
    fn no_icon_is_drawn_over_the_space_after_it_in_proportional_text() {
        assert_room_after_every_icon(&egui::FontFamily::Proportional, 1.0);
    }

    // Most icons of the monospace family are wider than their cell too, but the
    // space after them is a whole cell: the widest just touch the word.
    #[test]
    fn no_icon_is_drawn_over_the_space_after_it_in_monospace_text() {
        assert_room_after_every_icon(&egui::FontFamily::Monospace, 0.0);
    }

    #[test]
    fn the_users_terminal_font_is_never_a_proportional_face() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(&path, BUNDLED_REGULAR).expect("write temp font");

        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, path.to_str());
        let defs = registered_fonts(&ctx);
        let user = "user-primary".to_owned();
        assert_eq!(defs.families[&egui::FontFamily::Monospace][0], user);
        assert!(!defs.families[&egui::FontFamily::Proportional].contains(&user));
    }

    #[test]
    fn a_fallback_font_is_the_last_face_of_every_family_and_is_there_once() {
        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
        let mut defs = registered_fonts(&ctx);
        add_fallback_to_every_family(&mut defs, "fallback");
        add_fallback_to_every_family(&mut defs, "fallback");
        assert_eq!(defs.families.len(), 6);
        for (family, faces) in &defs.families {
            assert_eq!(faces.last().map(String::as_str), Some("fallback"));
            let count = faces.iter().filter(|face| *face == "fallback").count();
            assert_eq!(count, 1, "{family:?}");
        }
    }

    #[test]
    fn updating_to_the_same_family_registers_nothing() {
        let ctx = egui::Context::default();
        let mut fonts = ChromeFonts::without_system_fonts(&ctx, None);
        register_marker(&ctx);

        fonts.update(&ctx, None);

        assert!(
            registered_fonts(&ctx).font_data.contains_key("marker"),
            "an unchanged family must not re-register the chrome definitions over what egui holds"
        );
    }

    #[test]
    fn updating_to_a_new_family_registers_it_once() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(&path, BUNDLED_REGULAR).expect("write temp font");
        let family = path.to_str().expect("utf-8 temp path");

        let ctx = egui::Context::default();
        let mut fonts = ChromeFonts::without_system_fonts(&ctx, None);
        assert!(
            !registered_fonts(&ctx)
                .font_data
                .contains_key("user-primary")
        );

        fonts.update(&ctx, Some(family));
        assert_eq!(fonts.family(), Some(family));
        assert!(
            registered_fonts(&ctx)
                .font_data
                .contains_key("user-primary"),
            "a family change must register the new family's definitions"
        );

        register_marker(&ctx);
        fonts.update(&ctx, Some(family));
        assert!(
            registered_fonts(&ctx).font_data.contains_key("marker"),
            "the new family is now in place, so asking for it again registers nothing"
        );

        fonts.update(&ctx, None);
        assert_eq!(fonts.family(), None);
        assert!(
            !registered_fonts(&ctx)
                .font_data
                .contains_key("user-primary"),
            "going back to the default family registers the default definitions"
        );
    }

    #[test]
    fn definitions_built_from_one_resolution_share_its_bytes() {
        let (_dir, _path, db, family) = database_with_temp_font();
        let cache = FamilyCache::default();

        let first = cache.resolve(&db, &family).found("resolves");
        let second = cache.resolve(&db, &family).found("resolves again");

        let (a, b) = (first.font_data(), second.font_data());
        assert!(
            Arc::ptr_eq(&a.font, &b.font),
            "two definitions built from one resolution must hold the same blob"
        );
        assert_eq!(a.index, first.index);
    }

    /// A font file that exists but cannot be read, and a way to make it
    /// readable. `None` where the platform or the user (root) can read any
    /// file, so a read failure cannot be produced.
    #[cfg(unix)]
    fn unreadable_font_file(dir: &tempfile::TempDir) -> Option<std::path::PathBuf> {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.path().join("Locked.ttf");
        std::fs::write(&path, BUNDLED_REGULAR).expect("write temp font");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
            .expect("lock temp font");
        if std::fs::read(&path).is_ok() {
            return None;
        }
        Some(path)
    }

    #[cfg(unix)]
    fn make_readable(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
            .expect("unlock temp font");
    }

    #[cfg(unix)]
    #[test]
    fn a_family_whose_file_could_not_be_read_is_retried_by_the_same_family_update() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let Some(path) = unreadable_font_file(&dir) else {
            // Running as a user for whom no file is unreadable.
            return;
        };
        let family = path.to_str().expect("utf-8 temp path");

        let ctx = egui::Context::default();
        let mut fonts = ChromeFonts::without_system_fonts(&ctx, Some(family));
        assert_eq!(fonts.user_font, Some(UserFontOutcome::ReadFailed));
        assert!(
            !registered_fonts(&ctx)
                .font_data
                .contains_key("user-primary"),
            "the unreadable font is not registered"
        );
        assert!(
            fonts.needs_update(Some(family)),
            "the same family is to be tried again"
        );

        make_readable(&path);
        fonts.update(&ctx, Some(family));

        assert_eq!(fonts.user_font, Some(UserFontOutcome::Loaded));
        assert!(
            registered_fonts(&ctx)
                .font_data
                .contains_key("user-primary"),
            "the retry registered the font"
        );
        assert!(!fonts.needs_update(Some(family)), "now it is in place");
    }

    #[test]
    fn needs_update_is_true_for_a_new_family_or_one_that_could_not_be_read() {
        let ctx = egui::Context::default();
        let mut fonts = ChromeFonts::without_system_fonts(&ctx, None);

        let cases = [
            // (current family, its outcome, asked family, needs an update)
            (None, None, None, false),
            (None, None, Some("Other"), true),
            (Some("A"), Some(UserFontOutcome::Loaded), Some("A"), false),
            (
                Some("A"),
                Some(UserFontOutcome::NoSuchFamily),
                Some("A"),
                false,
            ),
            (
                Some("A"),
                Some(UserFontOutcome::ReadFailed),
                Some("A"),
                true,
            ),
            (Some("A"), Some(UserFontOutcome::Loaded), Some("B"), true),
            (
                Some("A"),
                Some(UserFontOutcome::ReadFailed),
                Some("B"),
                true,
            ),
            (Some("A"), Some(UserFontOutcome::Loaded), None, true),
        ];
        for (current, outcome, asked, expected) in cases {
            fonts.config.user_font = current.map(str::to_owned);
            fonts.user_font = outcome;
            assert_eq!(
                fonts.needs_update(asked),
                expected,
                "current {current:?} ({outcome:?}), asked {asked:?}"
            );
        }
    }

    #[test]
    fn a_family_no_font_matches_is_not_rebuilt_by_the_same_family_update() {
        let ctx = egui::Context::default();
        // A name that is neither an existing file nor an installed family.
        let family = "Freminal Test Family That Does Not Exist 0f3a";
        let mut fonts = ChromeFonts::without_system_fonts(&ctx, Some(family));
        assert_eq!(fonts.user_font, Some(UserFontOutcome::NoSuchFamily));

        register_marker(&ctx);
        fonts.update(&ctx, Some(family));

        assert!(
            registered_fonts(&ctx).font_data.contains_key("marker"),
            "a family with no match is not worth rebuilding"
        );
    }

    #[test]
    fn resolved_font_debug_prints_the_size_not_the_bytes() {
        let font = ResolvedFont {
            bytes: Arc::new(vec![7_u8; 1234]),
            index: 2,
        };
        let shown = format!("{font:?}");
        assert!(shown.contains("1234 bytes"), "{shown}");
        assert!(shown.contains("index: 2"), "{shown}");
        assert!(!shown.contains("7, 7"), "{shown}");
    }
}
