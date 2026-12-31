//! Running a decoded input and checking every step of it.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use freminal::gui::font_manager::FontManager;
use freminal::gui::ligature_shaping::LigatureShaping;
use freminal::gui::search_engine::{
    CaseMatching, CompiledQuery, MATCH_CAP, MatchTotal, QueryError, QuerySyntax, ScanOutcome,
    SearchQuery, SearchResults, SearchText, SearchedRows, Uninterrupted,
};
use freminal::gui::shaping::{ShapedLine, ShapingCache, VisibleContent, VisibleRowKeys};
use freminal_common::buffer_states::cluster_table::ClusterLookup;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::config::Config;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::consumer_work::input::{Action, Ligatures, Plan, QUERIES, decode};
use crate::consumer_work::limits::{Bounded, Over, check};
use crate::consumer_work::shaped_eq::{Difference, same_lines};
use crate::consumer_work::simple_search;
use crate::work::Counting;

/// Cell size in pixels, before and after any resize.
pub(super) const CELL_PX: (usize, usize) = (8, 16);

/// Run once before the first input, so that what is set up on first use is not
/// counted against it.
const WARM_UP: &[u8] = &[0, 0, 0, 65, 3, 0, 95, 1, 1, 105, 3, 9, 112, 0, 0, 65, 1, 0];

/// The least one shaping of the probe screen counts in a build whose GUI crate
/// is counted.
///
/// The work counter's own checks show only that this crate and the parser are
/// counted, and a GUI crate built without the flags would leave every bound on
/// its work trivially true.
///
/// Measured: 111,980, and 35,710 with the GUI crate alone built without the
/// flags, from what it instantiates in counted crates.
const LEAST_PROBE_SHAPING: u64 = 65_000;

/// The same for one search of the probe screen.
///
/// Measured: 12,489, and 2,620 with the GUI crate built without the flags.
const LEAST_PROBE_SEARCH: u64 = 6_000;

/// The columns and rows of the probe screen.
const PROBE_GRID: (usize, usize) = (80, 24);

/// Whether `work`, the count of `call`, is at least `least`. `None` is a build
/// with counting left out.
const fn counted_enough(
    call: &'static str,
    work: Option<u64>,
    least: u64,
) -> Result<(), SetupError> {
    match work {
        Some(work) if work < least => Err(SetupError::GuiUncounted { call, work, least }),
        _ => Ok(()),
    }
}

/// Line feeds fed to the state the last step left. More than the tallest grid,
/// so that rows cross the whole of any scrolling region.
pub(super) const LINE_FEEDS: usize = 64;

/// How an input that sends sized text opens each piece of it.
const SIZED_TEXT: &[u8] = b"\x1b]66;";

/// The bound the line feeds after `plan` are held to.
pub(super) fn line_feed_bound(plan: &Plan) -> Bounded {
    let sized = plan.steps.iter().any(|step| {
        step.bytes
            .windows(SIZED_TEXT.len())
            .any(|bytes| bytes == SIZED_TEXT)
    });
    if sized {
        Bounded::SizedTextLineFeeds
    } else {
        Bounded::LineFeeds
    }
}

/// Feed [`LINE_FEEDS`] line feeds to `emulator` as it is, and count that call
/// alone: the count, and the cells the grid has, once for each line feed.
///
/// A line feed scrolls only from the bottom margin of the scrolling region,
/// and only between the left and right margins, so the cursor is put there
/// first, by bytes that are not counted. Origin mode is turned off before
/// that, so that the position sent is the one on the screen.
///
/// Covered: whatever the input left behind, on the screen it left in use, with
/// its region, margins and line sizes. Not covered: the other screen, and the
/// other scrolls (reverse index, insert and delete lines, scroll up and down,
/// the wrap).
pub(super) fn feed_line_feeds(
    emulator: &mut TerminalEmulator,
    counting: &mut Counting,
) -> (Option<u64>, u64) {
    let buffer = emulator.internal.handler.buffer();
    let (_, bottom) = buffer.scroll_region();
    let (left, _) = buffer.left_right_margins();
    let park = format!("\x1b[?6l\x1b[{};{}H", bottom + 1, left + 1);
    emulator.handle_incoming_data(park.as_bytes());
    let (columns, rows) = emulator.win_size();
    let feeds = [b'\n'; LINE_FEEDS];
    let ((), work) = counting.measure(|| emulator.handle_incoming_data(&feeds));
    (work, count(LINE_FEEDS * columns * rows))
}

/// What a step got wrong. None of them says what the terminal holds: that is
/// the program's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The kept shaping cache and an empty one disagree.
    Shaping(Difference),
    /// The search engine and the simple search disagree.
    Search {
        engine: usize,
        simple: usize,
        first_difference: Option<usize>,
    },
    /// Work or memory over its bound.
    Bound(Over),
}

/// A [`Fault`] and the step it was found in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub step: usize,
    pub fault: Fault,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "step {}: ", self.step)?;
        match self.fault {
            Fault::Shaping(difference) => write!(f, "stale shaping: {difference}"),
            Fault::Search {
                engine,
                simple,
                first_difference,
            } => write!(
                f,
                "wrong search: the engine found {engine}, the simple search {simple}, first \
                 difference at match {first_difference:?}"
            ),
            Fault::Bound(over) => over.fmt(f),
        }
    }
}

/// Why no session could be set up.
#[derive(Debug)]
pub enum SetupError {
    Font(freminal::gui::font_manager::FontManagerError),
    Query(QueryError),
    /// A call into the GUI crate counted less than it can have run.
    GuiUncounted {
        call: &'static str,
        work: u64,
        least: u64,
    },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Font(error) => write!(f, "font setup: {error}"),
            Self::Query(error) => write!(f, "query setup: {error}"),
            Self::GuiUncounted { call, work, least } => write!(
                f,
                "the GUI crate is not counted: {call} counted {work}, under the {least} it runs \
                 at least"
            ),
        }
    }
}

impl std::error::Error for SetupError {}

/// A font manager over the bundled fonts and nothing else, so that a finding
/// does not depend on the host's fonts.
///
/// The default configuration names no family, so the primary face is the
/// bundled one; the system fonts it loads are then replaced by an empty set, so
/// the fallback search for a character no bundled face has finds nothing.
///
/// One manager serves every input of a process. What it keeps between them
/// are caches of answers that, with no system fonts, depend only on their keys,
/// so an earlier input cannot change what a later one draws.
///
/// # Errors
///
/// [`SetupError::Font`] when the bundled fonts cannot be loaded.
pub fn bundled_fonts() -> Result<FontManager, SetupError> {
    let mut fonts = FontManager::new(&Config::default(), 1.0).map_err(SetupError::Font)?;
    fonts.replace_font_database_for_bench(fontdb::Database::new());
    Ok(fonts)
}

/// What a step's shaping measured, with what it was measured against.
struct Shaped {
    kept: Vec<Arc<ShapedLine>>,
    new: Vec<Arc<ShapedLine>>,
    kept_work: Option<u64>,
    new_work: Option<u64>,
}

/// What lives as long as the fuzzing process.
pub struct Session {
    fonts: FontManager,
    cell_width: f32,
    queries: Vec<CompiledQuery>,
    counting: Counting,
}

impl Session {
    /// Set up with `counting`, and run one input uncounted so that nothing set
    /// up on first use is counted later.
    ///
    /// # Errors
    ///
    /// [`SetupError`] when the fonts or a query cannot be set up, or when
    /// `counting` does not see the work of the GUI crate.
    pub fn new(counting: Counting) -> Result<Self, SetupError> {
        let fonts = bundled_fonts()?;
        let cell_width = f32::from(u16::try_from(fonts.cell_width()).unwrap_or(u16::MAX));
        let queries = QUERIES
            .iter()
            .map(|text| {
                CompiledQuery::new(SearchQuery {
                    text: (*text).to_owned(),
                    syntax: QuerySyntax::Literal,
                    case: CaseMatching::Sensitive,
                })
            })
            .collect::<Result<_, _>>()
            .map_err(SetupError::Query)?;
        let mut session = Self {
            fonts,
            cell_width,
            queries,
            counting: Counting::LeftOut,
        };
        // A fault here is found again by any input that reaches it.
        let _ = session.run(WARM_UP);
        session.counting = counting;
        session.check_gui_is_counted()?;
        Ok(session)
    }

    /// Shape and search a screen full of one letter, and require that each
    /// counted what it must have run.
    fn check_gui_is_counted(&mut self) -> Result<(), SetupError> {
        let (columns, rows) = PROBE_GRID;
        let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
        emulator.handle_resize_event(columns, rows, CELL_PX.0, CELL_PX.1);
        emulator.handle_incoming_data(&vec![b'a'; columns * rows]);
        let snapshot = emulator.build_snapshot();
        let shaped = self.shape(
            &snapshot,
            &mut ShapingCache::new(),
            LigatureShaping::Disabled,
        );
        let buffer = emulator.internal.handler.buffer();
        let (chars, widths) = buffer.search_text_corpus();
        let searched = self.queries.first().map(|query| {
            self.counting.measure(|| {
                SearchText::extract(&chars, &widths, buffer.clusters(), buffer.row_base())
                    .scan(query, &mut Uninterrupted)
            })
        });
        let search_work = searched.and_then(|(_, work)| work);
        counted_enough("shaping", shaped.new_work, LEAST_PROBE_SHAPING)?;
        counted_enough("search", search_work, LEAST_PROBE_SEARCH)
    }

    /// Run `data` and check every step.
    ///
    /// # Errors
    ///
    /// The first [`Failure`].
    pub fn run(&mut self, data: &[u8]) -> Result<(), Failure> {
        let Some(plan) = decode(data) else {
            return Ok(());
        };
        self.run_plan(&plan)
    }

    fn run_plan(&mut self, plan: &Plan) -> Result<(), Failure> {
        let (mut emulator, _replies) = TerminalEmulator::new_headless(Some(plan.scrollback));
        emulator.handle_resize_event(plan.columns, plan.rows, CELL_PX.0, CELL_PX.1);
        let ligatures = match plan.ligatures {
            Ligatures::Off => LigatureShaping::Disabled,
            Ligatures::On => LigatureShaping::Enabled,
        };
        // The GUI clears its cache only when the fonts or the ligature setting
        // change, never for output, a resize or a scroll; neither changes here.
        let mut cache = ShapingCache::new();
        for (step, this) in plan.steps.iter().enumerate() {
            let fail = |fault| Failure { step, fault };
            emulator.handle_incoming_data(&this.bytes);
            apply(&mut emulator, this.action);
            emulator.internal.window_commands.clear();
            let snapshot = emulator.build_snapshot();

            let shaped = self.shape(&snapshot, &mut cache, ligatures);
            same_lines(&shaped.kept, &shaped.new)
                .map_err(|difference| fail(Fault::Shaping(difference)))?;
            let visible = visible_items(&snapshot);
            for (what, work) in [
                (Bounded::KeptShaping, shaped.kept_work),
                (Bounded::NewShaping, shaped.new_work),
            ] {
                if let Some(work) = work {
                    check(what, work, visible).map_err(|over| fail(Fault::Bound(over)))?;
                }
            }

            self.search(&emulator, plan, step).map_err(fail)?;

            let heap = emulator.internal.handler.buffer().heap_bytes();
            for (what, held) in [
                (Bounded::LinkText, heap.url_bytes),
                (Bounded::Blocks, heap.blocks_bytes),
            ] {
                check(what, count(held), count(this.expanded))
                    .map_err(|over| fail(Fault::Bound(over)))?;
            }
        }
        // Last, as it changes the state every check above reads.
        let (work, items) = feed_line_feeds(&mut emulator, &mut self.counting);
        if let Some(work) = work {
            check(line_feed_bound(plan), work, items).map_err(|over| Failure {
                step: plan.steps.len() - 1,
                fault: Fault::Bound(over),
            })?;
        }
        Ok(())
    }

    /// Shape the visible lines twice: through `cache` with the keys the GUI
    /// passes, and through an empty cache with none.
    fn shape(
        &mut self,
        snapshot: &TerminalSnapshot,
        cache: &mut ShapingCache,
        ligatures: LigatureShaping,
    ) -> Shaped {
        // This mirrors `FoldLayout::row_keys` and `visible_window_start` in the
        // GUI's terminal widget, with no command block folded: the first
        // snapshot row is that many buffer rows from the start.
        let window_start = snapshot
            .total_rows
            .saturating_sub(snapshot.term_height)
            .saturating_sub(snapshot.scroll_offset)
            .saturating_sub(snapshot.window_extra_rows);
        let first_row = snapshot.row_number_at(window_start);
        let keys = VisibleRowKeys::new(first_row, &snapshot.row_epochs)
            .with_multicells(snapshot.multicells());
        // No epochs, so no line has a key, but the same text sizing blocks.
        let unkeyed = VisibleRowKeys::new(first_row, &[]).with_multicells(snapshot.multicells());
        let content = |row_keys| VisibleContent {
            chars: &snapshot.visible_chars,
            widths: &snapshot.visible_widths,
            tags: &snapshot.visible_tags,
            clusters: &snapshot.clusters,
            term_width: snapshot.term_width,
            line_widths: &snapshot.visible_line_widths,
            row_keys,
        };
        let fonts = &mut self.fonts;
        let cell_width = self.cell_width;
        let (kept, kept_work) = self
            .counting
            .measure(|| cache.shape_visible(&content(keys), fonts, cell_width, ligatures));
        let (new, new_work) = self.counting.measure(|| {
            ShapingCache::new().shape_visible(&content(unkeyed), fonts, cell_width, ligatures)
        });
        Shaped {
            kept,
            new,
            kept_work,
            new_work,
        }
    }

    /// Search the buffer with the step's query both ways, and check the work.
    fn search(
        &mut self,
        emulator: &TerminalEmulator,
        plan: &Plan,
        step: usize,
    ) -> Result<(), Fault> {
        let index = plan.query_index(step);
        let (Some(query), Some(compiled)) = (QUERIES.get(index), self.queries.get(index)) else {
            return Ok(());
        };
        let buffer = emulator.internal.handler.buffer();
        let (chars, widths) = buffer.search_text_corpus();
        let clusters = buffer.clusters();
        let first_row = buffer.row_base();
        let (outcome, work) = self.counting.measure(|| {
            SearchText::extract(&chars, &widths, clusters, first_row)
                .scan(compiled, &mut Uninterrupted)
        });
        let expected =
            simple_search::search(&chars, &widths, clusters, first_row, query, MATCH_CAP);
        let found = match outcome {
            ScanOutcome::Finished(results) => results,
            // Nothing asks it to stop.
            ScanOutcome::Abandoned => SearchResults::default(),
        };
        let total = if expected.capped {
            MatchTotal::Capped
        } else {
            MatchTotal::Exact
        };
        if found.matches != expected.matches
            || found.total != total
            || found.searched != SearchedRows::All
        {
            return Err(Fault::Search {
                engine: found.matches.len(),
                simple: expected.matches.len(),
                first_difference: found
                    .matches
                    .iter()
                    .zip(&expected.matches)
                    .position(|(a, b)| a != b),
            });
        }
        if let Some(work) = work {
            check(Bounded::Search, work, text_items(&chars, clusters)).map_err(Fault::Bound)?;
        }
        Ok(())
    }
}

/// Feed a step's action to the emulator, as the GUI's requests would.
pub(super) fn apply(emulator: &mut TerminalEmulator, action: Action) {
    match action {
        Action::Draw => {}
        Action::Scroll { rows_back } => emulator.set_requested_scroll_offset(rows_back),
        Action::Resize { columns, rows } => {
            emulator.handle_resize_event(columns, rows, CELL_PX.0, CELL_PX.1);
        }
        Action::Idle => {
            let buffer = emulator.internal.handler.buffer_mut();
            let _ = buffer.compact_idle_scrollback(usize::MAX);
            let _ = buffer.compress_idle_scrollback(usize::MAX);
        }
    }
}

fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// The cells of `chars` and every byte of text past one in each.
fn text_items(chars: &[TChar], clusters: &impl ClusterLookup) -> u64 {
    count(
        chars
            .iter()
            .map(|cell| match cell {
                TChar::Cluster(id) => clusters.cluster_str(*id).map_or(1, str::len).max(1),
                TChar::Ascii(_) | TChar::Space | TChar::Utf8(..) | TChar::NewLine => {
                    cell.as_bytes_with(clusters).len().max(1)
                }
            })
            .sum(),
    )
}

/// What the visible window holds: its cells and their text, and the text of
/// each link on it once, however many runs carry it.
fn visible_items(snapshot: &TerminalSnapshot) -> u64 {
    let mut seen = HashSet::new();
    let links: u64 = snapshot
        .visible_tags
        .iter()
        .filter_map(|tag| tag.url.as_ref())
        .filter(|url| seen.insert(Arc::as_ptr(url)))
        .map(|url| count(url.url.len() + url.id.as_ref().map_or(0, String::len)))
        .sum();
    text_items(&snapshot.visible_chars, &snapshot.clusters).saturating_add(links)
}

#[cfg(test)]
mod tests {
    use freminal::gui::font_manager::{FaceId, GlyphStyle};

    use freminal_buffer::row::Row;
    use freminal_common::buffer_states::modes::declrmm::Declrmm;
    use freminal_common::buffer_states::url::{MAX_URL_BYTES, Url};

    use super::*;
    use crate::consumer_work::input::{ROW_CHOICES, Step, Token, link_url};
    use crate::corpus_files::seeds;

    fn seed(name: &str) -> Plan {
        let (_, data) = seeds("consumer_work")
            .into_iter()
            .find(|(found, _)| found == name)
            .unwrap_or_else(|| panic!("no seed {name}"));
        decode(&data).unwrap()
    }

    /// The state after every step of `plan`.
    fn replay(plan: &Plan) -> TerminalEmulator {
        let (mut emulator, _replies) = TerminalEmulator::new_headless(Some(plan.scrollback));
        emulator.handle_resize_event(plan.columns, plan.rows, CELL_PX.0, CELL_PX.1);
        for Step { bytes, action, .. } in &plan.steps {
            emulator.handle_incoming_data(bytes);
            apply(&mut emulator, *action);
        }
        emulator
    }

    /// A cell of a replayed buffer.
    struct Cell {
        colors: String,
        url: Option<Arc<Url>>,
    }

    /// Every cell of the history and the screen, oldest row first, read back
    /// through snapshots as the GUI scrolls.
    fn cells(emulator: &mut TerminalEmulator) -> Vec<Cell> {
        emulator.set_requested_scroll_offset(0);
        let first = emulator.build_snapshot();
        let (rows, height) = (first.max_scroll_offset, first.term_height);
        let mut cells = Vec::new();
        let mut read = 0;
        for top in (0..=rows).step_by(height) {
            emulator.set_requested_scroll_offset(rows - top);
            let snapshot = emulator.build_snapshot();
            let mut row = top;
            for (at, character) in snapshot.visible_chars.iter().enumerate() {
                if matches!(character, TChar::NewLine) {
                    row += 1;
                } else if row >= read {
                    let tag = snapshot
                        .visible_tags
                        .iter()
                        .find(|tag| (tag.start..tag.end).contains(&at))
                        .unwrap();
                    cells.push(Cell {
                        colors: format!("{:?}", tag.colors),
                        url: tag.url.clone(),
                    });
                }
            }
            read = top + height;
        }
        cells
    }

    /// The cells that carry a link.
    fn linked(cells: &[Cell]) -> Vec<(&Cell, &str)> {
        cells
            .iter()
            .filter_map(|cell| Some((cell, cell.url.as_ref()?.url.as_str())))
            .collect()
    }

    fn sent(plan: &Plan) -> String {
        plan.steps
            .iter()
            .map(|step| String::from_utf8_lossy(&step.bytes).into_owned())
            .collect()
    }

    #[test]
    fn only_the_bundled_fonts_are_used() {
        let mut fonts = bundled_fonts().unwrap();
        let regular = GlyphStyle {
            bold: false,
            italic: false,
        };
        let (face, glyph) = fonts.resolve_glyph('A', regular);
        assert_eq!(face, FaceId::PrimaryRegular);
        assert_ne!(glyph, 0);
        assert_eq!(fonts.resolve_glyph('\u{1f600}', regular).0, FaceId::Emoji);
        // No bundled face has these: a host font would be `System`.
        for uncovered in ['\u{6f22}', '\u{915}', '\u{10fffd}'] {
            assert_eq!(
                fonts.resolve_glyph(uncovered, regular),
                (FaceId::PrimaryRegular, 0),
                "{uncovered:?}"
            );
        }
    }

    #[test]
    fn every_seed_passes_every_oracle() {
        let mut session = Session::new(Counting::LeftOut).unwrap();
        for (name, data) in seeds("consumer_work") {
            assert_eq!(session.run(&data), Ok(()), "{name}");
        }
        assert_eq!(session.run(WARM_UP), Ok(()));
    }

    #[test]
    fn every_seed_leaves_compressed_history() {
        for (name, data) in seeds("consumer_work") {
            let emulator = replay(&decode(&data).unwrap());
            let heap = emulator.internal.handler.buffer().heap_bytes();
            assert!(heap.blocks_bytes > 0, "{name}");
        }
    }

    fn distinct<'a>(links: &[(&Cell, &'a str)]) -> HashSet<&'a str> {
        links.iter().map(|(_, url)| *url).collect()
    }

    /// The linked cells of the buffer's uncompressed rows, and how many
    /// separate copies of link text they hold. A snapshot cannot say: it
    /// merges equal neighbouring runs.
    fn copies_held(emulator: &TerminalEmulator) -> (usize, usize) {
        let held: Vec<_> = emulator
            .internal
            .handler
            .buffer()
            .rows()
            .iter()
            .flat_map(Row::cells)
            .filter_map(|cell| cell.tag().url.as_ref().map(Arc::as_ptr))
            .collect();
        (held.len(), held.iter().collect::<HashSet<_>>().len())
    }

    #[test]
    fn the_one_link_seed_carries_it_over_alternating_styles() {
        let plan = seed("one-link-alternating-styles");
        assert_eq!(sent(&plan).matches("\x1b]8;;http").count(), 1);
        let cells = cells(&mut replay(&plan));
        let links = linked(&cells);
        assert_eq!(distinct(&links), HashSet::from([link_url(11, 0).as_str()]));
        assert_eq!(links.len(), 2_048);
        assert!(
            links
                .windows(2)
                .all(|pair| pair[0].0.colors != pair[1].0.colors)
        );
    }

    #[test]
    fn the_two_link_seed_interleaves_nearly_identical_links() {
        let cells = cells(&mut replay(&seed("two-near-links-interleaved")));
        let links = linked(&cells);
        let (a, b) = (link_url(8, 0), link_url(8, 1));
        assert_eq!(a[..a.len() - 1], b[..b.len() - 1]);
        assert_ne!(a, b);
        assert_eq!(links.len(), 64);
        assert!(links.chunks(2).all(|pair| pair[0].1 == a && pair[1].1 == b));
    }

    #[test]
    fn the_twice_sent_seed_holds_two_copies_until_the_history_is_compressed() {
        let mut plan = seed("one-link-sent-twice");
        let url = link_url(13, 0);
        assert_eq!(url.len(), MAX_URL_BYTES);

        let cells_now = cells(&mut replay(&plan));
        let links = linked(&cells_now);
        assert_eq!(distinct(&links), HashSet::from([url.as_str()]));
        assert_eq!(links.len(), 2);

        // The first step ends before anything is compressed, which stores
        // equal links as one.
        plan.steps.truncate(1);
        assert_eq!(copies_held(&replay(&plan)), (2, 2));
    }

    #[test]
    fn the_across_blocks_seed_keeps_one_link_over_many_compressed_blocks() {
        let mut emulator = replay(&seed("one-link-across-blocks"));
        let url = link_url(0x8d, 0);
        assert_eq!(url.len(), MAX_URL_BYTES);
        let heap = emulator.internal.handler.buffer().heap_bytes();
        let cells = cells(&mut emulator);
        let links = linked(&cells);
        assert_eq!(distinct(&links), HashSet::from([url.as_str()]));
        // Two columns, so more than eight blocks of 256 rows carry it.
        assert!(links.len() > 2 * 8 * 256, "{}", links.len());
        // Held once, however many blocks share it.
        assert_eq!(heap.url_bytes, url.len());
        assert!(heap.blocks_bytes > 0);
        assert!(heap.blocks_bytes < url.len(), "{}", heap.blocks_bytes);
    }

    /// The character and the link of every column of the last `rows` rows.
    fn grid(
        emulator: &TerminalEmulator,
        (columns, rows): (usize, usize),
    ) -> Vec<Vec<(TChar, Option<String>)>> {
        let buffer = emulator.internal.handler.buffer();
        let screen = buffer.rows().len() - rows;
        buffer
            .rows()
            .iter()
            .skip(screen)
            .map(|row| {
                let mut cells: Vec<_> = row
                    .cells()
                    .iter()
                    .map(|cell| {
                        let url = cell.tag().url.as_ref().map(|url| url.url.clone());
                        (*cell.tchar(), url)
                    })
                    .collect();
                cells.resize(columns, (TChar::Space, None));
                cells
            })
            .collect()
    }

    /// That `after` is `before` with nothing left between the columns `left`
    /// and `right` of the rows `region`, and everything else as it was.
    fn assert_emptied(
        before: &[Vec<(TChar, Option<String>)>],
        after: &[Vec<(TChar, Option<String>)>],
        (left, right): (usize, usize),
        region: std::ops::Range<usize>,
    ) {
        assert_eq!(after.len(), before.len());
        for (row, cells) in after.iter().enumerate() {
            if region.contains(&row) {
                assert_eq!(cells[..left], before[row][..left], "row {row}");
                assert_eq!(cells[right..], before[row][right..], "row {row}");
                assert!(cells[left..right].iter().all(|cell| cell.0 == TChar::Space));
            } else {
                assert_eq!(*cells, before[row], "row {row}");
            }
        }
    }

    #[test]
    fn the_margins_seed_scrolls_only_between_its_margins() {
        let plan = seed("line-feeds-between-margins");
        let size = (plan.columns, plan.rows);
        assert_eq!(size, (132, 40));
        // 40 rows of 132 columns, margins at columns 35 to 100, then 8 line
        // feeds on the bottom row. No wide character straddles a margin, so
        // every cell outside them stays as it was.
        let (left, right, feeds) = (34, 100, 8);
        let mut first = plan.clone();
        first.steps.truncate(1);
        let before = grid(&replay(&first), size);
        assert_eq!(before.len(), 40);
        assert!(
            before
                .iter()
                .all(|row| row.iter().any(|cell| cell.0 != TChar::Space))
        );
        let linked = |rows: &[Vec<(TChar, Option<String>)>]| {
            rows.iter()
                .flat_map(|row| &row[left..right])
                .filter(|cell| cell.1.is_some())
                .count()
        };
        assert!(linked(&before[feeds..]) > 0);

        let emulator = replay(&plan);
        let buffer = emulator.internal.handler.buffer();
        assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Enabled);
        assert_eq!(buffer.left_right_margins(), (left, right - 1));
        let after = grid(&emulator, size);
        assert_ne!(after, before);
        for (row, cells) in after.iter().enumerate() {
            assert_eq!(cells[..left], before[row][..left], "row {row}");
            assert_eq!(cells[right..], before[row][right..], "row {row}");
            match before.get(row + feeds) {
                Some(from) => assert_eq!(cells[left..right], from[left..right], "row {row}"),
                None => assert!(cells[left..right].iter().all(|cell| cell.0 == TChar::Space)),
            }
        }
        assert!(linked(&after) > 0);
    }

    #[test]
    fn the_counted_line_feeds_reach_a_scroll_between_the_margins() {
        // More line feeds than the tallest grid has rows.
        assert!(ROW_CHOICES.iter().all(|&rows| rows < LINE_FEEDS));

        let plan = seed("line-feeds-between-margins");
        let size = (plan.columns, plan.rows);
        let mut emulator = replay(&plan);
        let before = grid(&emulator, size);
        let (work, items) = feed_line_feeds(&mut emulator, &mut Counting::LeftOut);
        assert_eq!(work, None);
        assert_eq!(items, 64 * 132 * 40);
        assert_emptied(&before, &grid(&emulator, size), (34, 100), 0..40);

        // The cursor left above the region and left of the margins, where a
        // line feed would only move it.
        let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
        emulator.handle_resize_event(10, 6, CELL_PX.0, CELL_PX.1);
        emulator.handle_incoming_data(&[b'x'; 60]);
        emulator.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[1;1H");
        let before = grid(&emulator, (10, 6));
        let (_, items) = feed_line_feeds(&mut emulator, &mut Counting::LeftOut);
        assert_eq!(items, 64 * 10 * 6);
        assert_emptied(&before, &grid(&emulator, (10, 6)), (2, 8), 1..5);
    }

    #[test]
    fn the_cursor_is_put_at_the_left_margin_with_origin_mode_on() {
        let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
        emulator.handle_resize_event(10, 6, CELL_PX.0, CELL_PX.1);
        emulator.handle_incoming_data(&[b'x'; 60]);
        // With origin mode on, a position is counted from the margin and the
        // top of the region.
        emulator.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[2;5r\x1b[?6h");
        let before = grid(&emulator, (10, 6));
        let _ = feed_line_feeds(&mut emulator, &mut Counting::LeftOut);
        let cursor = emulator.build_snapshot().cursor_pos;
        assert_eq!((cursor.x, cursor.y), (2, 4));
        assert_emptied(&before, &grid(&emulator, (10, 6)), (2, 8), 1..5);
    }

    #[test]
    fn sized_text_sent_in_any_step_picks_the_higher_line_feed_bound() {
        let bound = |operations: &[[u8; 3]]| {
            let data: Vec<u8> = [0, 0, 0]
                .into_iter()
                .chain(operations.iter().flatten().copied())
                .collect();
            line_feed_bound(&decode(&data).unwrap())
        };
        let block = [Token::Block.byte(), 0, 0];
        let link = [Token::LinkedCells.byte(), 3, 5];
        let draw = [Token::Draw.byte(), 0, 0];
        assert_eq!(bound(&[link, draw]), Bounded::LineFeeds);
        assert_eq!(bound(&[block]), Bounded::SizedTextLineFeeds);
        assert_eq!(bound(&[block, draw, link]), Bounded::SizedTextLineFeeds);
        assert_eq!(bound(&[link, draw, block]), Bounded::SizedTextLineFeeds);
    }

    /// A copy of the link in each compressed block, held uncompressed, is over
    /// the bound that holds what the buffer keeps now.
    #[test]
    fn a_link_copied_into_each_block_is_over_the_bound() {
        let plan = seed("one-link-across-blocks");
        let expanded = count(plan.steps.last().unwrap().expanded);
        let emulator = replay(&plan);
        let buffer = emulator.internal.handler.buffer();
        let held = buffer.heap_bytes().blocks_bytes;
        // A block holds at most 256 rows, so there are at least this many.
        let blocks = (buffer.rows().len() - plan.rows) / 256;
        assert!(blocks >= 8, "{blocks}");

        assert_eq!(check(Bounded::Blocks, count(held), expanded), Ok(()));
        let copied = held + blocks * MAX_URL_BYTES;
        assert!(check(Bounded::Blocks, count(copied), expanded).is_err());
    }

    #[test]
    fn three_extra_copies_of_the_longest_link_are_over_the_bound() {
        let data = [0, 0, 0, Token::LinkedCells.byte(), 0, 13];
        let plan = decode(&data).unwrap();
        let expanded = count(plan.steps.last().unwrap().expanded);
        let emulator = replay(&plan);
        let held = emulator.internal.handler.buffer().heap_bytes().url_bytes;
        assert_eq!(held, MAX_URL_BYTES);

        assert_eq!(check(Bounded::LinkText, count(held), expanded), Ok(()));
        let copied = held + 3 * MAX_URL_BYTES;
        assert!(check(Bounded::LinkText, count(copied), expanded).is_err());
    }

    #[test]
    fn a_count_too_low_for_the_gui_crate_is_refused() {
        for least in [LEAST_PROBE_SHAPING, LEAST_PROBE_SEARCH] {
            assert!(counted_enough("call", Some(least), least).is_ok());
            assert!(counted_enough("call", None, least).is_ok());
            assert!(counted_enough("call", Some(least - 1), least).is_err());
        }
        // What the probe counts with the GUI crate built without the flags.
        assert!(counted_enough("shaping", Some(35_710), LEAST_PROBE_SHAPING).is_err());
        let refused = counted_enough("search", Some(2_620), LEAST_PROBE_SEARCH).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "the GUI crate is not counted: search counted 2620, under the 6000 it runs at least"
        );
    }

    #[test]
    fn a_fault_says_where_and_not_what() {
        let failure = Failure {
            step: 2,
            fault: Fault::Search {
                engine: 1,
                simple: 2,
                first_difference: None,
            },
        };
        assert_eq!(
            failure.to_string(),
            "step 2: wrong search: the engine found 1, the simple search 2, first difference \
             at match None"
        );
    }
}
