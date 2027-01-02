// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Test fixtures for GUI code that needs real tabs, panes and a
//! [`FreminalGui`]: panes whose `input_tx` is observable, windows made of
//! them, and an app holding those windows.
//!
//! It also holds a headless harness that runs the terminal widget's `show`
//! over real snapshots, frame by frame.
//!
//! None of it spawns a PTY or a notification service.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use clap::Parser;
use conv2::ConvUtil;
use crossbeam_channel::{Receiver, Sender};
use freminal_common::args::Args;
use freminal_common::buffer_states::fonts::{
    BlinkState, Concealment, FontDecorationFlags, FontWeight,
};
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::Config;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::{InputEvent, SearchCorpus, SelectionShape, WindowCommand};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::WindowId;

use super::app_impl::window_bench::detached_pane;
use super::font_manager::{FaceId, FontManager, GlyphStyle};
use super::ligature_shaping::LigatureShaping;
use super::panes::{Pane, PaneId, PaneIdGenerator};
use super::pty::{CommandAdmission, CommandFinishedEvent, WindowCommandBudget};
use super::renderer::WindowPostRenderer;
use super::renderer::gpu::WindowFill;
use super::shaping::TextRun;
use super::tabs::{Tab, TabId, TabManager};
use super::terminal::FreminalTerminalWidget;
use super::terminal::input::PaneFocus;
use super::terminal::widget::InputSuppression;
use super::view_state::ViewState;
use super::window_overlay::TerminalHold;
use super::{FreminalGui, StartupState};

/// A key released and pressed again, unmodified, which egui sees as a fresh
/// press even when the key was already down from an earlier frame.
///
/// egui decides for itself whether a press is a repeat: one for a key it
/// still has as down is marked so, whatever the event says.
pub(super) fn tap(pressed: egui::Key) -> Vec<egui::Event> {
    [false, true]
        .into_iter()
        .map(|down| egui::Event::Key {
            key: pressed,
            physical_key: Some(pressed),
            pressed: down,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .collect()
}

/// A [`FramelessHost`](super::viewport_effects::FramelessHost) that records
/// what it is asked, in order, instead of waking an event loop or touching an OS
/// window: repaint requests, title changes, user-attention requests and close
/// requests.
#[derive(Debug, Default)]
pub(super) struct RecordingSink {
    requests: std::cell::RefCell<Vec<WindowId>>,
    titles: std::cell::RefCell<Vec<(WindowId, String)>>,
    attention: std::cell::RefCell<Vec<(WindowId, egui::UserAttentionType)>>,
    closes: std::cell::RefCell<Vec<WindowId>>,
}

impl RecordingSink {
    /// The windows asked to repaint so far, in request order.
    pub(super) fn requests(&self) -> Vec<WindowId> {
        self.requests.borrow().clone()
    }

    /// The OS window titles set so far, with their windows, in order.
    pub(super) fn titles(&self) -> Vec<(WindowId, String)> {
        self.titles.borrow().clone()
    }

    /// The user-attention requests made so far, with their windows, in order.
    pub(super) fn attention_requests(&self) -> Vec<(WindowId, egui::UserAttentionType)> {
        self.attention.borrow().clone()
    }

    /// The windows asked to close so far, in request order.
    pub(super) fn close_requests(&self) -> Vec<WindowId> {
        self.closes.borrow().clone()
    }
}

impl super::follow_up_frame::RepaintSink for RecordingSink {
    fn request_repaint(&self, window_id: WindowId) {
        self.requests.borrow_mut().push(window_id);
    }
}

impl super::viewport_effects::FramelessHost for RecordingSink {
    fn set_title(&self, window_id: WindowId, title: &str) {
        self.titles.borrow_mut().push((window_id, title.to_owned()));
    }

    fn request_user_attention(&self, window_id: WindowId, kind: egui::UserAttentionType) {
        self.attention.borrow_mut().push((window_id, kind));
    }

    fn request_close(&self, window_id: WindowId) {
        self.closes.borrow_mut().push(window_id);
    }
}

/// Where assistive technology is told `node` is, in points at a scale of 1.
pub(super) fn accessible_rect(node: &egui::accesskit::Node) -> Option<egui::Rect> {
    use conv2::ConvUtil as _;
    let bounds = node.bounds()?;
    let at = |x: f64, y: f64| Some(egui::pos2(x.approx_as().ok()?, y.approx_as().ok()?));
    Some(egui::Rect::from_min_max(
        at(bounds.x0, bounds.y0)?,
        at(bounds.x1, bounds.y1)?,
    ))
}

/// Where each text field is.
pub(super) fn fields_of(tree: &egui::accesskit::TreeUpdate) -> Vec<egui::Rect> {
    use egui::accesskit::Role;
    let fields = tree.nodes.iter().filter(|(_, node)| {
        matches!(
            node.role(),
            Role::TextInput | Role::MultilineTextInput | Role::PasswordInput
        )
    });
    fields
        .filter_map(|(_, node)| accessible_rect(node))
        .collect()
}

/// Whether a text put at `text` is the one in `field`, with `padding` around it. A
/// text is put on a whole pixel, which may move it by up to a point.
pub(super) fn is_padded(field: egui::Rect, text: egui::Pos2, padding: egui::Vec2) -> bool {
    let inset = text - field.min;
    (inset.x - padding.x).abs() <= 1.0 && (inset.y - padding.y).abs() <= 1.0
}

/// The natural column spans for `chars`, as the snapshot's `visible_widths`
/// would carry them for plain content: 0 at `NewLine`, otherwise the
/// character's own width (2 for wide characters, 1 for the rest).
pub(super) fn natural_widths(chars: &[freminal_common::buffer_states::tchar::TChar]) -> Vec<u8> {
    chars
        .iter()
        .map(|c| match c {
            freminal_common::buffer_states::tchar::TChar::NewLine => 0,
            other => u8::try_from(other.natural_width().columns()).unwrap_or(1),
        })
        .collect()
}

/// A `FontManager` over the default configuration: the bundled font at scale 1.
pub(super) fn test_font_manager() -> FontManager {
    FontManager::new_for_tests(&Config::default(), 1.0).unwrap()
}

/// A run of `text` in the primary regular face with one column width per code
/// point (a cell's width on its first code point, 0 on the rest).
pub(super) fn text_run(text: &str, widths: &[usize]) -> TextRun {
    TextRun {
        col_start: 0,
        col_count: widths.iter().sum(),
        face_id: FaceId::PrimaryRegular,
        style: GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty()),
        font_weight: FontWeight::Normal,
        font_decorations: FontDecorationFlags::empty(),
        colors: freminal_common::buffer_states::cursor::StateColors::default(),
        url: None,
        text: text.to_string(),
        char_widths: widths.to_vec(),
        blink: BlinkState::None,
        concealment: Concealment::Visible,
        block: None,
    }
}

/// A pane publishing `snapshot`, with the receiver of its input channel.
///
/// Built on [`detached_pane`], the one constructor for a pane with no PTY, so
/// a field added to `Pane` is set in one place.
pub(super) fn pane_with_input_rx(
    pane_id: PaneId,
    snapshot: TerminalSnapshot,
) -> (Pane, Receiver<InputEvent>) {
    let (pane, input_rx) = detached_pane(pane_id);
    pane.arc_swap.store(Arc::new(snapshot));
    (pane, input_rx)
}

/// A program-status record in `state`, reported at clock value `updated`.
pub(super) fn status_entry(
    state: freminal_common::buffer_states::program_status::ReportedState,
    updated: u64,
) -> freminal_terminal_emulator::snapshot::ProgramStatusEntry {
    freminal_terminal_emulator::snapshot::ProgramStatusEntry {
        id: None,
        state,
        app: None,
        title: None,
        msg: None,
        updated,
    }
}

/// Publish `entries` as `pane`'s program-status records, leaving the rest of
/// its snapshot as it was.
pub(super) fn publish_program_status(
    pane: &Pane,
    entries: Vec<freminal_terminal_emulator::snapshot::ProgramStatusEntry>,
) {
    let mut snapshot = TerminalSnapshot::clone(&pane.arc_swap.load());
    snapshot.program_status = entries.into();
    pane.arc_swap.store(Arc::new(snapshot));
}

/// A tab with one pane whose input receiver is returned.
pub(super) fn tab_with_input_rx(id: TabId, pane_id: PaneId) -> (Tab, Receiver<InputEvent>) {
    let (pane, input_rx) = detached_pane(pane_id);
    (Tab::new(id, pane), input_rx)
}

/// A window of `count` tabs (one pane each) and the panes' receivers.
pub(super) fn window_of(
    ids: &mut crate::gui::panes::PaneIdGenerator,
    count: u64,
) -> (TabManager, Vec<Receiver<InputEvent>>) {
    let (first, rx) = tab_with_input_rx(TabId::first(), ids.next_id());
    let mut receivers = vec![rx];
    let mut tabs = TabManager::new(first);
    for n in 1..count {
        let (tab, rx) = tab_with_input_rx(TabId::offset(n), ids.next_id());
        tabs.add_tab(tab);
        receivers.push(rx);
    }
    (tabs, receivers)
}

/// One window's panes: `(pane id, receiver of its input channel)` per pane,
/// in tab order.
pub(super) type WindowPanes = Vec<(PaneId, Receiver<InputEvent>)>;

/// A [`FreminalGui`] built from `config` holding one window per entry of
/// `tab_counts`, each with that many tabs of one pane. Returns the app and,
/// per window, its panes' `(id, input receiver)` pairs in tab order.
///
/// Window `n` (counting from 1) has the id `WindowId::for_test(n)`.
pub(super) fn gui_with_windows(
    config: &Config,
    tab_counts: &[u64],
) -> (FreminalGui, Vec<WindowPanes>) {
    gui_with_startup(config, tab_counts, StartupState::default())
}

/// [`gui_with_windows`] over the given startup state, for a test that needs
/// the app to start from something other than the empty default.
pub(super) fn gui_with_startup(
    config: &Config,
    tab_counts: &[u64],
    startup: StartupState,
) -> (FreminalGui, Vec<WindowPanes>) {
    let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
    let repaint_handle = Arc::new(OnceLock::new());
    // Empty injected state: the fixture must not read the developer's
    // persisted state or layout library.
    let mut gui = FreminalGui::with_startup_state(
        config.clone(),
        Args::parse_from(["freminal"]),
        Arc::clone(&repaint_handle),
        freminal_common::config::ConfigFiles::default(),
        Arc::clone(&window_post),
        Arc::new(arc_swap::ArcSwapOption::empty()),
        startup,
    );
    let ctx = egui::Context::default();
    let mut ids = PaneIdGenerator::new(0);
    let mut panes = Vec::new();
    for (n, &count) in (1_u64..).zip(tab_counts) {
        // The widget comes from the method production uses, which in a test
        // build takes the bundled fonts only.
        let widget = gui.new_terminal_widget_or_exit(&ctx);
        let (first, first_rx) = tab_with_input_rx(TabId::first(), ids.next_id());
        let mut window = FreminalGui::new_per_window_state(
            first,
            widget,
            ColorScheme::Light,
            Arc::clone(&window_post),
            Arc::clone(&repaint_handle),
        );
        let mut receivers = vec![first_rx];
        for k in 1..count {
            let (tab, rx) = tab_with_input_rx(TabId::offset(k), ids.next_id());
            window.tabs.add_tab(tab);
            receivers.push(rx);
        }
        let mut pane_ids = Vec::new();
        for tab in &window.tabs {
            if let Ok(tab_panes) = tab.pane_tree.iter_panes() {
                pane_ids.extend(tab_panes.into_iter().map(|p| p.id));
            }
        }
        gui.windows.insert(WindowId::for_test(n), window);
        panes.push(pane_ids.into_iter().zip(receivers).collect());
    }
    (gui, panes)
}

/// [`gui_with_windows`] whose layout library is a fresh temporary directory,
/// returned with the app. The directory is deleted when the returned
/// [`tempfile::TempDir`] drops, so keep it for the length of the test.
///
/// The default fixture has no layout library at all; use this one when a test
/// saves, discovers or restores layouts.
pub(super) fn gui_with_layout_library(
    config: &Config,
    tab_counts: &[u64],
) -> (FreminalGui, Vec<WindowPanes>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("create a temporary layout library");
    let startup = StartupState {
        layout_library_dir: Some(dir.path().to_path_buf()),
        ..StartupState::default()
    };
    let (gui, panes) = gui_with_startup(config, tab_counts, startup);
    (gui, panes, dir)
}

/// The pane `pane_id` of window `window_id`, for a test to reach into.
///
/// Panics when the window or the pane does not exist.
pub(super) fn pane_mut(gui: &mut FreminalGui, window_id: WindowId, pane_id: PaneId) -> &mut Pane {
    gui.windows
        .get_mut(&window_id)
        .and_then(|win| {
            win.tabs
                .iter_mut()
                .find_map(|tab| tab.pane_tree.find_mut(pane_id))
        })
        .unwrap_or_else(|| panic!("no pane {pane_id} in window {window_id:?}"))
}

/// The feeding end of one pane's window-command channel: stands in for the PTY
/// thread, admitting each command against the pane's budget the way the PTY
/// thread does, so the drain's release balances.
pub(super) struct WindowCommandFeed {
    tx: Sender<WindowCommand>,
    budget: WindowCommandBudget,
}

impl WindowCommandFeed {
    /// Queue `command` on the pane, as the PTY thread would.
    pub(super) fn send(&self, command: WindowCommand) {
        assert_eq!(
            self.budget.admit(&command),
            CommandAdmission::Admitted,
            "the pane's window-command budget refused {command:?}"
        );
        self.tx
            .send(command)
            .unwrap_or_else(|e| panic!("send: {e}"));
    }
}

/// Replace the window-command channel of a pane with one the test feeds.
pub(super) fn feed_window_commands(
    gui: &mut FreminalGui,
    window_id: WindowId,
    pane_id: PaneId,
) -> WindowCommandFeed {
    let pane = pane_mut(gui, window_id, pane_id);
    let (tx, rx) = crossbeam_channel::unbounded();
    pane.window_cmd_rx = rx;
    WindowCommandFeed {
        tx,
        budget: pane.window_cmd_budget.clone(),
    }
}

/// Replace the command-finished channel of a pane with one the test feeds.
pub(super) fn feed_command_events(
    gui: &mut FreminalGui,
    window_id: WindowId,
    pane_id: PaneId,
) -> Sender<CommandFinishedEvent> {
    let pane = pane_mut(gui, window_id, pane_id);
    let (tx, rx) = crossbeam_channel::unbounded();
    pane.command_event_rx = rx;
    tx
}

/// The number of columns every [`ShowHarness`] pane is sized to.
const HARNESS_COLS: u16 = 40;
/// The number of rows every [`ShowHarness`] pane is sized to.
const HARNESS_ROWS: u16 = 12;

/// A pixel count as `f32`. A cell dimension is a few dozen pixels, far inside
/// what `u16` (and so a lossless `f32` conversion) holds.
fn pixels_f32(pixels: u32) -> f32 {
    f32::from(u16::try_from(pixels).unwrap_or(u16::MAX))
}

/// The egui context's scale in the harness: one logical point per physical
/// pixel, so the pane's physical-pixel rects and its logical ones coincide.
pub(super) const HARNESS_PIXELS_PER_POINT: f32 = 1.0;

/// Cut a search corpus from `emulator` that says it took no time to cut.
///
/// The next request waits ten times as long as the last cut took. Left as
/// measured, how busy the machine is would decide whether a test's request goes
/// out. A test about that wait sets the cost itself.
pub(super) fn cut_search_corpus(emulator: &mut TerminalEmulator) -> SearchCorpus {
    let mut corpus = emulator.internal.handler.search_corpus(0);
    corpus.cut_cost = Duration::ZERO;
    corpus
}

/// A terminal widget that [`FreminalTerminalWidget::show`] can be driven
/// through, frame by frame, without a window or a GL context.
///
/// `show` touches GL only inside the `PaintCallback` closure it registers for
/// egui's paint phase. The harness runs `show` inside a headless egui pass and
/// discards the pass output unpainted, so that closure never runs: everything
/// `show` decides on the CPU (the dirty evaluation, the cursor-quad baselines,
/// the pane damage, the input path) is exercised, and nothing it would draw is.
///
/// The harness holds the pieces one pane needs: the widget, its render state
/// and cache, the view state, the channels, a present region and a binding
/// map. Snapshots come from a headless emulator sized to the harness grid,
/// with a steady cursor and the cursor trail off, so the cursor's blink phase
/// and glide never contribute to a frame's outcome.
pub(super) struct ShowHarness {
    /// The egui context every pass runs in.
    pub(super) ctx: egui::Context,
    pub(super) widget: FreminalTerminalWidget,
    /// The ligature mode the frames are shaped in.
    pub(super) ligatures: LigatureShaping,
    pub(super) render_state: Arc<Mutex<super::terminal::RenderState>>,
    pub(super) cache: super::terminal::PaneRenderCache,
    pub(super) view_state: ViewState,
    /// Whether the pane is at a password prompt (echo off): the cursor is a
    /// lock.
    pub(super) echo: super::terminal::cursor_appearance::EchoState,
    /// Whether a pane-border drag holds input back in the frames shown.
    pub(super) border_drag: InputSuppression,
    /// Where the last pass painted the password lock, in physical pixels
    /// (the harness's scale is 1), top-left origin; empty when it painted none.
    pub(super) lock_paints: Vec<egui::Rect>,
    /// The ink egui tessellated for each lock glyph painted (the advance box
    /// united with the mesh bounds), in the same space as `lock_paints`.
    pub(super) lock_inks: Vec<egui::Rect>,
    /// The command-block gutter's left inset in logical points; zero is off.
    pub(super) gutter_inset: f32,
    /// Every text the last pass painted through the plain egui painter: the
    /// rectangle it covers (top-left origin), its text and its colour. The
    /// lock glyph is excluded.
    pub(super) text_paints: Vec<(egui::Rect, String, egui::Color32)>,
    /// Every filled rectangle the last pass painted through the plain egui
    /// painter (gutter strips, the progress bar, overlays), top-left origin.
    pub(super) rect_paints: Vec<(egui::Rect, egui::Color32)>,
    /// Receives what the pane's input path sends to the PTY.
    pub(super) input_rx: Receiver<InputEvent>,
    input_tx: crossbeam_channel::Sender<InputEvent>,
    search_reply_tx: super::search_reply::SearchReplySender,
    search_buffer_rx: Receiver<SearchCorpus>,
    present_region: Arc<Mutex<freminal_windowing::PresentRegion>>,
    binding_map: freminal_common::keybindings::BindingMap,
    pub(super) command_blocks: freminal_common::config::CommandBlocksConfig,
    emulator: freminal_terminal_emulator::interface::TerminalEmulator,
    /// Keeps the emulator's reply channel open and drained.
    _pty_write_rx: Receiver<freminal_terminal_emulator::io::PtyWrite>,
    screen_rect: egui::Rect,
    /// What `show` is told lies beneath the pane.
    pub(super) window_fill: WindowFill,
    /// The frame time of the passes to come, in seconds; `None` lets egui
    /// advance it.
    pub(super) frame_time: Option<f64>,
}

impl ShowHarness {
    /// A harness over the default configuration with the cursor trail off.
    pub(super) fn new() -> Self {
        let mut config = Config::default();
        config.cursor.trail = false;
        let ctx = egui::Context::default();
        let widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .unwrap_or_else(|e| panic!("terminal widget: {e}"));

        let (cell_w, cell_h) = widget.cell_size();
        let (mut emulator, pty_write_rx) =
            freminal_terminal_emulator::interface::TerminalEmulator::new_headless(None);
        emulator
            .set_win_size(
                usize::from(HARNESS_COLS),
                usize::from(HARNESS_ROWS),
                usize::try_from(cell_w).unwrap_or(1),
                usize::try_from(cell_h).unwrap_or(1),
            )
            .unwrap_or_else(|e| panic!("emulator size: {e}"));
        // DECSCUSR 2: a steady block cursor.
        emulator.handle_incoming_data(b"\x1b[2 q");

        // The grid plus a margin, in logical points (the context scale is 1).
        let screen_rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(
                f32::from(HARNESS_COLS).mul_add(pixels_f32(cell_w), 40.0),
                f32::from(HARNESS_ROWS).mul_add(pixels_f32(cell_h), 40.0),
            ),
        );

        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let (search_reply_tx, search_buffer_rx) = super::search_reply::search_reply_channel();
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));

        Self {
            ctx,
            widget,
            ligatures: LigatureShaping::from_config(&Config::default().font),
            render_state: super::terminal::new_render_state(window_post),
            cache: super::terminal::PaneRenderCache::new(),
            view_state: ViewState::new(),
            echo: super::terminal::cursor_appearance::EchoState::Normal,
            border_drag: InputSuppression::Accepting,
            lock_paints: Vec::new(),
            lock_inks: Vec::new(),
            gutter_inset: 0.0,
            rect_paints: Vec::new(),
            text_paints: Vec::new(),
            input_rx,
            input_tx,
            search_reply_tx,
            search_buffer_rx,
            present_region: Arc::new(Mutex::new(freminal_windowing::PresentRegion::Full)),
            binding_map: freminal_common::keybindings::BindingMap::default(),
            command_blocks: Config::default().command_blocks,
            emulator,
            _pty_write_rx: pty_write_rx,
            screen_rect,
            // Models a window whose own theme is the pane's (the emulator's
            // default), opaque.
            window_fill: WindowFill {
                color: freminal_common::themes::CATPPUCCIN_MOCHA.background,
                opacity: 1.0,
            },
            frame_time: None,
        }
    }

    /// Take the pane's acknowledgement of a followed reflow, as the PTY thread
    /// does.
    pub(super) fn acknowledge_reflow(
        &mut self,
        generation: freminal_terminal_emulator::ReflowGeneration,
    ) {
        self.emulator.acknowledge_reflow(generation);
    }

    /// Which rebuild branch the last frame took: what the paint callback
    /// uploads, whatever the damage was widened to afterwards.
    pub(super) fn rebuild_branch(&self) -> super::terminal::widget::RebuildBranch {
        self.cache.last_frame_rebuild_branch
    }

    /// Ask the emulator to show the view `offset` rows back from the live
    /// bottom, as the GUI does, and snapshot the result.
    pub(super) fn scroll_to(&mut self, offset: usize) -> TerminalSnapshot {
        self.emulator.set_requested_scroll_offset(offset);
        self.emulator.build_snapshot()
    }

    /// Answer a search request from the harness's buffer, as the PTY thread
    /// does.
    pub(super) fn send_search_reply(&mut self) {
        let corpus = self.emulator_search_corpus();
        self.send_corpus(corpus);
    }

    /// Cut a corpus from the harness's buffer without delivering it yet.
    pub(super) fn emulator_search_corpus(&mut self) -> SearchCorpus {
        cut_search_corpus(&mut self.emulator)
    }

    /// Deliver a corpus to the pane.
    pub(super) fn send_corpus(&self, corpus: SearchCorpus) {
        self.search_reply_tx.send(corpus);
    }

    /// Wait for the pane's search thread to finish what it has been given,
    /// and take in what it found, as a later frame does.
    pub(super) fn settle_search(&mut self) {
        self.view_state
            .search_state
            .settle(self.view_state.applied_reflow);
    }

    /// How many search replies the pane has not taken yet.
    pub(super) fn unread_search_replies(&self) -> usize {
        self.search_buffer_rx.len()
    }

    /// Feed `bytes` to the harness's emulator and snapshot the result.
    pub(super) fn feed(&mut self, bytes: &[u8]) -> TerminalSnapshot {
        // Nothing is read for nothing: a batch, even an empty one, would mark
        // every search corpus stale.
        if !bytes.is_empty() {
            self.emulator.handle_incoming_data(bytes);
        }
        self.emulator.build_snapshot()
    }

    /// Resize the harness's emulator to `cols` columns, keeping the grid's
    /// height, and snapshot the result. A width change reflows the buffer.
    pub(super) fn resize_to_cols(&mut self, cols: u16) -> TerminalSnapshot {
        let (cell_w, cell_h) = self.widget.cell_size();
        self.emulator.handle_resize_event(
            usize::from(cols),
            usize::from(HARNESS_ROWS),
            usize::try_from(cell_w).unwrap_or(1),
            usize::try_from(cell_h).unwrap_or(1),
        );
        self.emulator.build_snapshot()
    }

    /// Bring the harness's row anchors up to `snap`'s reflows, as the window
    /// does each frame before the pane is shown.
    pub(super) fn follow_reflow(&mut self, snap: &TerminalSnapshot) {
        super::panes::reflow_anchors::follow_reflow(&mut self.view_state, snap, &self.input_tx);
    }

    /// The row of the harness's buffer that starts with `prefix`, searched
    /// through the rows `snap` retains. Panics if there is none.
    pub(super) fn row_starting_with(
        &self,
        snap: &TerminalSnapshot,
        prefix: &str,
    ) -> freminal_common::buffer_states::row_number::RowNumber {
        let last_col = prefix.chars().count().saturating_sub(1);
        (0..snap.total_rows)
            .map(|index| snap.row_number_at(index))
            .find(|&row| {
                self.emulator
                    .extract_selection_text(row, 0, row, last_col, SelectionShape::Linear)
                    == prefix
            })
            .unwrap_or_else(|| panic!("no row starts with {prefix:?}"))
    }

    /// The text of the one cell `cell` names in the harness's buffer.
    pub(super) fn text_at(&self, cell: super::view_state::LogicalCell) -> String {
        self.emulator.extract_selection_text(
            cell.row,
            cell.col,
            cell.row,
            cell.col,
            SelectionShape::Linear,
        )
    }

    /// The cell size the widget measured, in physical pixels as `f32`.
    pub(super) fn cell_size_f32(&self) -> (f32, f32) {
        let (cell_w, cell_h) = self.widget.cell_size();
        (pixels_f32(cell_w), pixels_f32(cell_h))
    }

    /// The framebuffer height in physical pixels that `show` derives from the
    /// harness's screen rect (the context scale is 1).
    pub(super) fn framebuffer_height_px(&self) -> i32 {
        self.screen_rect
            .max
            .y
            .ceil()
            .approx_as_by::<i32, conv2::RoundToNearest>()
            .unwrap_or(0)
    }

    /// Run `show` for the active pane over `snap` in one headless egui pass
    /// whose raw input carries `events`, then discard the pass output.
    pub(super) fn show_frame(&mut self, snap: &TerminalSnapshot, events: Vec<egui::Event>) {
        self.show_frame_as(snap, events, PaneFocus::Active);
    }

    /// [`Self::show_frame`] for a pane with `pane_focus`.
    pub(super) fn show_frame_as(
        &mut self,
        snap: &TerminalSnapshot,
        events: Vec<egui::Event>,
        pane_focus: PaneFocus,
    ) {
        self.show_pass(snap, events, pane_focus, InputSuppression::Accepting);
    }

    /// [`Self::show_frame`] with `live` saying whether an overlay owns input
    /// this frame, as the window tells `show` through `ui_overlay_open`.
    pub(super) fn show_frame_with_overlay(
        &mut self,
        snap: &TerminalSnapshot,
        live: InputSuppression,
    ) {
        self.show_pass(snap, Vec::new(), PaneFocus::Active, live);
    }

    /// Deliver `pending` raw keys the way the window does after `show`: held
    /// back or sent according to the harness pane's suppression as the last
    /// frame decided it.
    pub(super) fn deliver_raw_keys(
        &mut self,
        snap: &TerminalSnapshot,
        pending: &mut Vec<freminal_windowing::RawKeyEvent>,
    ) {
        let suppression = self.cache.raw_key_suppression(&self.view_state);
        let _ = super::terminal::input::deliver_pending_raw_keys(
            self.widget.raw_key_queue(pending),
            suppression,
            &self.input_tx,
            snap,
            &[],
            freminal_common::config::MacosOptionAsAlt::None,
            &mut super::panes::PaneLife::Running,
        );
    }

    fn show_pass(
        &mut self,
        snap: &TerminalSnapshot,
        events: Vec<egui::Event>,
        pane_focus: PaneFocus,
        live: InputSuppression,
    ) {
        let raw_input = egui::RawInput {
            screen_rect: Some(self.screen_rect),
            time: self.frame_time,
            events,
            ..egui::RawInput::default()
        };
        // Named so the call below does not pass bare `true` / `false`.
        let hold = match live {
            InputSuppression::Suppressed => TerminalHold::Held,
            InputSuppression::Accepting => TerminalHold::Free,
        };
        let border_drag_active = self.border_drag == InputSuppression::Suppressed;
        let is_echo_off = self.echo == super::terminal::cursor_appearance::EchoState::EchoOff;
        let is_active_pane = matches!(pane_focus, PaneFocus::Active);
        let mut pane_life = super::panes::PaneLife::Running;
        let output = self.ctx.run_ui(raw_input, |ui| {
            let _ = self.widget.show(
                ui,
                snap,
                self.ligatures,
                &mut self.view_state,
                &self.render_state,
                &mut self.cache,
                &self.input_tx,
                &self.search_buffer_rx,
                hold,
                border_drag_active,
                self.window_fill,
                0.5,
                freminal_common::config::BackgroundImageMode::Cover,
                &self.command_blocks,
                self.gutter_inset,
                &self.binding_map,
                is_echo_off,
                is_active_pane,
                super::frame_drain::WindowFocus::Focused,
                PaneId::first(),
                None,
                &[],
                &self.present_region,
                super::terminal::SplitBorderHover::Clear,
                &mut pane_life,
                super::window_overlay::KeyboardOwner::Pane(
                    PaneId::first(),
                    super::window_overlay::PaneSurface::SearchBar,
                ),
            );
        });
        let lock_glyph = super::icons::ChromeIcon::Lock.glyph();
        self.lock_paints = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == lock_glyph => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
            .collect();
        self.rect_paints = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill != egui::Color32::TRANSPARENT => {
                    Some((rect.rect, rect.fill))
                }
                _ => None,
            })
            .collect();
        self.text_paints = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() != lock_glyph => Some((
                    text.galley.rect.translate(text.pos.to_vec2()),
                    text.galley.text().to_string(),
                    text.galley
                        .job
                        .sections
                        .first()
                        .map_or(text.fallback_color, |section| section.format.color),
                )),
                _ => None,
            })
            .collect();
        self.lock_inks = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == lock_glyph => Some(
                    text.galley
                        .rect
                        .union(text.galley.mesh_bounds)
                        .translate(text.pos.to_vec2()),
                ),
                _ => None,
            })
            .collect();
        // No painter consumes this pass, so the texture deltas it carries must
        // be defused explicitly.
        output.drop_without_applying_deltas();
    }
}

/// The fixture's own guarantee to the tests built on it.
#[cfg(test)]
mod fixture_font_tests {
    use super::*;
    use crate::gui::fonts::FontSource;

    #[test]
    fn no_window_of_the_fixture_reads_the_host_fonts() {
        let (gui, _) = gui_with_windows(&Config::default(), &[1, 2]);

        assert_eq!(gui.windows.len(), 2);
        for (id, win) in &gui.windows {
            assert_eq!(
                win.terminal_widget.chrome_font_source(),
                FontSource::Test,
                "the chrome fonts of window {id:?} read the host"
            );
            assert_eq!(
                win.terminal_widget.terminal_font_source(),
                FontSource::Test,
                "the terminal fonts of window {id:?} read the host"
            );
        }
    }
}
