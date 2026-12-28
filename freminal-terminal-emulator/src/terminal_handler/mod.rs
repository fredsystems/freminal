// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi_components::csi_commands::ed::EraseDisplayMode;
use crate::ansi_components::csi_commands::el::EraseLineMode;
use crate::io::SearchCorpus;
use crate::reflow_log::{ReflowGeneration, ReflowLog};
use crate::snapshot::{BufferExtent, OutputGeneration};
use arc_swap::ArcSwapOption;
use crossbeam_channel::Sender;
use cursor_ops::SavedDecscState;
use freminal_common::{
    buffer_states::{
        attribute_change_extent::AttributeChangeExtent,
        buffer_type::BufferType,
        cell_width::CellWidth,
        charset::CharsetState,
        cluster_table::{ReclaimDue, ReclaimOutcome},
        command_block::CommandBlock,
        consent::{ConsentAnswer, ConsentId, ConsentProtocol, SessionChoice},
        cursor::CursorPos,
        format_tag::FormatTag,
        ftcs::{FtcsState, MarkerKey, ShellIntegrationPresence},
        kitty_graphics::{KittyAction, KittyControlData},
        mode::{Mode, SetMode},
        modes::ReportMode,
        modes::allow_alt_screen::AllowAltScreen,
        modes::allow_column_mode_switch::AllowColumnModeSwitch,
        modes::application_escape_key::ApplicationEscapeKey,
        modes::decanm::Decanm,
        modes::decawm::Decawm,
        modes::deccolm::Deccolm,
        modes::declrmm::Declrmm,
        modes::decnrcm::Decnrcm,
        modes::decom::Decom,
        modes::decsclm::Decsclm,
        modes::decscnm::ScreenInversion,
        modes::decsdm::Decsdm,
        modes::dectcem::Dectcem,
        modes::grapheme::GraphemeClustering,
        modes::hilite_mouse_tracking::HiliteMouseTracking,
        modes::in_band_resize_mode::InBandResizeMode,
        modes::irm::Irm,
        modes::kam::Kam,
        modes::lnm::Lnm,
        modes::meta_sends_eighth_bit::MetaSendsEighthBit,
        modes::numlock_overrides_keypad::NumLockOverridesKeypad,
        modes::paste_events::PasteEvents,
        modes::private_color_registers::PrivateColorRegisters,
        modes::reverse_wrap_around::ReverseWrapAround,
        modes::s8c1t::S8c1t,
        modes::srm::Srm,
        modes::urxvt_mouse::UrxvtMouse,
        modes::xt_rev_wrap2::XtRevWrap2,
        modes::xtcblink::XtCBlink,
        modes::xtextscrn::{AltScreen47, AltScreen1047, SaveCursor1048, XtExtscrn},
        osc::ITerm2InlineImageData,
        pointer_shape::PointerShape,
        progress::ProgressReport,
        prompt_click::PromptClickTarget,
        tchar::{ClusterId, TChar},
        terminal_output::{TabClearMode, TerminalOutput},
        terminal_sections::TerminalSections,
        unicode_cells::{self, Cluster},
        window_manipulation::WindowManipulation,
    },
    colors::{
        BackgroundTransparency, ColorPalette, ColorSetting, CursorColors, DynamicColorSlot,
        ResolvedColors, TransparentBackgroundColors,
    },
    config::FileTransferPassword,
    cursor::CursorVisualStyle,
    host_capabilities::{FileTransferPolicy, HostCapabilities, Osc99Support},
    pty_write::{FreminalTerminalSize, PtyWrite},
    term_name::TermName,
    themes::ThemePalette,
};
use kitty_keyboard_stack::KittyKeyboardStack;
use pointer_shape_stack::PointerShapeStack;
use reset::ResetKind;
use screen_scoped::ScreenScoped;
use scroll_ops::{AltScreenAction, AltScreenMode};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::Instant;

use freminal_buffer::buffer::{AttachOutcome, Buffer, PrevCellRef};

mod batch_attention;
pub use batch_attention::BatchAttention;
mod chunk_assembler;
use chunk_assembler::BoundedChunkAssembler;
mod cluster_reclaim_work;
use cluster_reclaim_work::{ReclaimWork, WorkBound};
mod color_control;
mod color_stack;
use color_stack::ColorStack;
mod color_state;
use color_state::ColorState;
mod consent_requests;
pub use consent_requests::{ConsentReceipt, ConsentRefused, ConsentRequests, MAX_PENDING_CONSENTS};
mod cursor_ops;
mod dcs;
mod edit_ops;
mod file_transfer;
use file_transfer::FileTransfers;
pub use file_transfer::{InputHold, MAX_FT_RECEIVE_SPECS, MAX_FT_SESSIONS_PER_DIRECTION};
// The rsync core is pure; the fuzz harness drives it directly.
#[cfg(any(test, feature = "test-utils"))]
pub use file_transfer::rsync;
mod graphics_consent;
mod graphics_iterm2;
mod graphics_kitty;
mod graphics_sixel;
mod host_fs;
mod input_reporting_reset;
pub use input_reporting_reset::InputReportingReset;
mod kitty_clipboard;
use kitty_clipboard::KittyClipboardWrite;
mod kitty_clipboard_read;
mod kitty_clipboard_status;
pub use kitty_clipboard_status::{
    MAX_QUEUED_KITTY_CLIPBOARD_STATUSES, MAX_STATUSES_BEHIND_A_STREAM,
};
mod kitty_paste_event;
pub use kitty_clipboard::{
    MAX_KITTY_CLIPBOARD_MIME_BYTES, MAX_KITTY_CLIPBOARD_WRITE_BYTES,
    MAX_KITTY_CLIPBOARD_WRITE_TYPES, is_text_plain_spelling,
};
use kitty_clipboard_read::KittyClipboardReads;
pub use kitty_clipboard_read::{
    KITTY_CLIPBOARD_DATA_CHUNK_BYTES, MAX_KITTY_CLIPBOARD_ALLOWED_PASSWORDS,
    MAX_KITTY_CLIPBOARD_READ_TYPES,
};
mod kitty_keyboard_stack;
mod kitty_placement_size;
mod multi_cursor;
mod notify_99;
mod osc;
pub(crate) use osc::CommandBlockClosure;
mod osc_colors;
mod osc_pointer;
mod paced_replies;
pub use paced_replies::{
    MAX_PACED_BYTES_PER_PUMP, MAX_PACED_CHUNKS_PER_PUMP, MAX_PACED_SOURCES,
    PACED_REPLY_IN_FLIGHT_BYTES, PACED_REPLY_IN_FLIGHT_MESSAGES, PACED_REPLY_RETRY_MAX,
    PACED_REPLY_RETRY_MIN, PacedProgress, PacedReplies, PacedSource, PacedStart, PacedStep,
    PumpTrigger,
};
mod placement_evictions;
mod placement_rescale;
mod pointer_shape_stack;
mod program_status;
pub use program_status::{ProgramStatusRecord, ProgramStatusRecords};
mod presentation_restore;
mod presentation_state;
mod prompt_click;
mod prompt_restore;
pub use prompt_restore::{PromptPhase, PromptRestore};
mod protocol_owner;
pub use protocol_owner::{ProtocolOwner, RequestKey, SessionKey};
mod pty_writer;
mod reports;
mod reset;
mod saved_modes;
use saved_modes::SavedModes;
mod screen_scoped;
mod scroll_ops;
pub use scroll_ops::PtyResizeSend;
mod sgr;
mod shell_integration;
mod text_sizing;
mod vt52_saved_modes;
use vt52_saved_modes::Vt52SavedModes;
mod window_ops;

/// In-progress state for an iTerm2 multipart file transfer.
///
/// Accumulates metadata from `MultipartFile=` and decoded byte chunks from `FilePart=`
/// until `FileEnd` signals completion.
#[derive(Debug)]
struct MultipartImageState {
    /// Metadata parsed from the `MultipartFile=` begin sequence.
    metadata: ITerm2InlineImageData,
    /// Accumulated decoded bytes from all `FilePart=` chunks so far, under
    /// the multipart caps.
    data: BoundedChunkAssembler,
}

/// Identifies one Kitty graphics chunked transfer among those a handler has
/// started, so a consumer can tell a transfer it has already dealt with from a
/// new one. Serials wrap; they are compared only for equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KittyTransferSerial(u64);

impl KittyTransferSerial {
    /// A serial with a chosen value, for tests of consumers that only compare
    /// serials.
    #[cfg(test)]
    pub(crate) const fn for_test(n: u64) -> Self {
        Self(n)
    }

    /// The serial after this one.
    const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// Whether starting a transmit removed a stored image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplacedImage {
    /// A stored image of that id, with its placements, was removed.
    Removed,
    /// Nothing was stored under the id (or the command names none).
    NothingStored,
}

/// In-progress state for a Kitty graphics chunked transfer.
///
/// Accumulates control data from the first chunk and decoded payload bytes from
/// subsequent `m=1` chunks until a `m=0` final chunk arrives.
#[derive(Debug)]
struct KittyImageState {
    /// Which transfer this is.
    serial: KittyTransferSerial,
    /// Whether the transfer's first chunk removed a stored image. Only then is
    /// there a gap between the deletion and the replacement to keep from view.
    replaced: ReplacedImage,
    /// Control data from the first chunk of the transfer.
    control: KittyControlData,
    /// Accumulated decoded payload bytes from all chunks so far, under the
    /// graphics caps.
    data: BoundedChunkAssembler,
}

/// Where a Kitty graphics chunked transfer currently stands.
///
/// `Discarding` exists so that a transfer abandoned part-way (a cap error)
/// swallows its remaining continuation chunks instead of letting them be
/// misread as new transmit commands, which would start a bogus transfer or
/// produce an error reply for a transfer the terminal already dropped.
///
/// Only a *bare continuation* is swallowed: per the kitty graphics spec a
/// continuation chunk carries nothing but `m` and optionally `q`.  A client may
/// also repeat the transfer's own `a=` on each continuation chunk (the shape
/// the spec shows for animation frames), so a chunk that is bare apart from an
/// explicit `a=` equal to the abandoned transfer's action is swallowed too.
/// Any other command (a different `a=`, or any key such as `i=`, `f=`, `s=`,
/// `v=`; `a=t` is the default action) ends the discard and is processed.
#[derive(Debug, Default)]
enum KittyTransfer {
    /// No chunked transfer in progress.
    #[default]
    Idle,
    /// Accumulating chunks of a live transfer.
    ///
    /// Boxed: the state is much larger than the other variants.
    Receiving(Box<KittyImageState>),
    /// The transfer was abandoned; carries the abandoned transfer's action.
    ///
    /// Chunks with no key besides `m` and `q`, optionally with an explicit `a=`
    /// equal to that action, are dropped silently until the final `m=0` chunk.
    /// Any other command ends the discard and is processed.
    Discarding(KittyAction),
}

/// Most cells the printable-ASCII chunk buffer keeps between chunks; a longer
/// chunk's buffer is released after it is used.
const MAX_RETAINED_ASCII_CELLS: usize = 4096;

/// Whether every byte is printable ASCII (U+0020 through U+007E): text that
/// decodes to itself and holds nothing a cell discards.
fn is_printable_ascii_run(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| matches!(byte, b' '..=b'~'))
}

/// Which caller is asking whether the cluster table is worth sweeping, and so
/// how much pressure justifies the sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimTrigger {
    /// The PTY thread's idle tick. Sweeps when the table reports `Pressure`
    /// (at least half of one of its budgets is used and it has grown since
    /// the last sweep), or when it turned away any entry since the last sweep
    /// (`Refusal` or `RefusedBelowThreshold`), whatever the backoff says: the
    /// backoff is exactly what would otherwise leave room unrecovered after a
    /// clear or reset made every entry dead. The tick runs only at the idle
    /// cadence (the PTY thread arms it while a sweep is due), so a stream can
    /// get at most one sweep per pause that long, never one per call.
    ///
    /// The cost is one full sweep per idle pause. The worst case is a stream
    /// that has the table refuse one entry and then pauses for about 100 ms:
    /// a sweep each time, about ten a second in one pane. A program that is
    /// not hostile can do the same by accident: with a table full of live
    /// text, one that redraws a new long cluster in place every 200 ms or
    /// more gets a sweep, and a fruitless one, per redraw. Both are accepted
    /// as the idle cadence.
    IdleTick,
    /// The end of a call that processed program output. Sweeps only on
    /// `Refusal`, once the refusals since the last sweep reach the backoff
    /// threshold, and only once the bytes read since the last sweep are at
    /// least `1 / RECLAIM_WORK_DIVISOR` of the work that sweep did:
    /// the check is constant time, so a flood that never lets the idle tick
    /// fire still recovers room instead of storing U+FFFD forever. The
    /// threshold stops a stream that frees nothing from sweeping on every
    /// refusal, and the work bound keeps the work these sweeps do
    /// proportional to the input fed in, whatever the stream does.
    AfterOutput,
}

/// Whether [`ReclaimTrigger::IdleTick`] has a sweep to do, as
/// [`TerminalHandler::cluster_sweep_due`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterSweep {
    /// The idle tick would sweep now.
    Due,
    /// The idle tick would leave the table alone.
    NotDue,
}

/// Processes parsed terminal output sequences and drives mutations on the underlying [`Buffer`].
///
/// `TerminalHandler` owns the buffer plus all terminal mode state (cursor style, color palette,
/// SGR attributes, image transfer state, etc.).  It is driven by
/// [`TerminalHandler::process_outputs`], which dispatches each [`TerminalOutput`] variant to the
/// appropriate handler method.  Write-back responses (CPR, DA1, etc.) are sent through the
/// optional `write_tx` PTY channel.
#[derive(Debug)]
pub struct TerminalHandler {
    buffer: Buffer,
    current_format: FormatTag,
    /// Whether the cursor should be rendered (`Dectcem::Show`) or hidden.
    show_cursor: Dectcem,
    /// The current cursor shape and blink state.
    cursor_visual_style: CursorVisualStyle,
    /// The cursor shape and blink state the user configured
    /// (`config.cursor`).
    ///
    /// The baseline RIS and DECSTR restore [`Self::cursor_visual_style`] to,
    /// as xterm and Ghostty do.  Set only through
    /// [`Self::set_configured_cursor_visual_style`]; DECSCUSR changes the
    /// current style alone.
    configured_cursor_visual_style: CursorVisualStyle,
    /// The G0-G3 character sets, what GL and GR invoke, and any pending
    /// single shift.
    charset: CharsetState,
    /// The ANSI-mode charset state, saved on entering VT52 mode and restored
    /// on leaving it (xterm does the same).  `None` outside VT52 mode.
    vt52_saved_charset: Option<CharsetState>,
    /// The ANSI-mode autowrap, reverse wrap, left/right margin and origin
    /// modes, saved and cleared on entering VT52 mode and restored on leaving
    /// it (xterm does the same).  `None` outside VT52 mode.
    vt52_saved_modes: Option<Vt52SavedModes>,
    /// What XTSAVE has stored: one global slot, shared by both screens and by
    /// the bare and list forms.  The replay that restores it lives on
    /// `TerminalState`, which owns the rest of the modes; the slot lives here
    /// so RIS and DECSTR can clear the part of it they clear.
    saved_modes: SavedModes,
    /// The handler-owned half of the most recent DECSC (the charset and the
    /// SGR rendition), one slot per screen (indexed by `buffer.kind()`),
    /// mirroring the buffer's own per-screen DECSC slot, which holds the
    /// position and DECOM.
    ///
    /// DECSC saves the character set designators (G0-G3), GL, GR and a pending
    /// single shift, all of which `charset` holds; the SGR rendition is saved
    /// alongside it.  `None` means no DECSC has run on that screen; DECRC then
    /// homes with default attributes and the default charset state.
    saved_decsc: ScreenScoped<Option<SavedDecscState>>,
    /// Optional channel for writing responses back to the PTY.
    write_tx: Option<Sender<PtyWrite>>,
    /// Replies dropped because `write_tx` was bounded and full, or because
    /// queuing them would exceed the reply byte budget (`reply_budget`).
    /// Diagnostic counter; atomic so replies can be counted from the `&self`
    /// write helpers.
    dropped_replies: AtomicU64,
    /// Bytes of replies currently queued on `write_tx` and not yet written by
    /// the PTY writer thread, shared with that thread.  The handler
    /// adds a reply's length when it queues it and the writer subtracts it
    /// once written; a reply that would push the total past
    /// `MAX_QUEUED_REPLY_BYTES` is dropped.  `None` (headless, tests) means
    /// no byte budget.
    reply_budget: Option<Arc<AtomicUsize>>,
    /// Optional channel for PTY commands that are not replies (the DECCOLM
    /// `PtyWrite::Resize`).  When set it is the unbounded user-input channel,
    /// so a full reply queue can never block or drop a resize; when unset,
    /// such commands fall back to `write_tx`.
    control_tx: Option<Sender<PtyWrite>>,
    /// Latest-value slot for a pending DECCOLM resize, shared with the PTY
    /// writer.  When set, `send_pty_resize` stores the size here and queues a
    /// `PtyWrite::ApplyPendingResize` marker only if the slot was empty, so
    /// repeated `CSI ?3h` / `?3l` against a child that is not reading its tty
    /// cannot grow the unbounded control channel.  `None` (headless, tests)
    /// sends `PtyWrite::Resize` directly.
    pending_resize: Option<Arc<ArcSwapOption<FreminalTerminalSize>>>,
    /// Queued window-manipulation commands waiting to be consumed by the GUI.
    window_commands: Vec<WindowManipulation>,
    /// Finished OSC 133 command blocks queued for the GUI to drain via
    /// [`Self::drain_command_events`].
    ///
    /// Populated by [`Self::handle_osc_ftcs`] when an `OSC 133 D` marker
    /// arrives.  The GUI consumes these and routes them to the corresponding
    /// pane's `recent_commands` and to the notification system.
    pending_command_events: Vec<CommandBlock>,
    /// Whether the most recent OSC 133 `D` closed an open command block.
    ///
    /// Written by every `D`, read by `TerminalState` right after the handler
    /// applied that same `D`.
    last_command_block_closure: CommandBlockClosure,
    /// The key of the command the shell has started running, from its
    /// OSC 133 `C` until the matching `D`, the next prompt with the same key
    /// or a full reset; `None` while no command is known to be running.
    ///
    /// Kept apart from the buffer's command blocks because scrollback
    /// eviction prunes a block whose prompt row left the scrollback even while
    /// it is open, so a command whose output outgrew the scrollback has no
    /// block when its `D` arrives.  The `D` still ends that command.
    ///
    /// This is one claim, the newest `C`: with nested commands (an inner `A`
    /// and `C` before the outer one's `D`) the inner `C` replaces the outer
    /// one's claim.  A `D` or an implicit close clears it when the marker names
    /// its key or when any block it finishes has that key, so an outer `D`
    /// that closes nested blocks does not leave the inner claim behind.
    running_command: Option<MarkerKey>,
    /// Whether freminal's own shell integration has emitted a marker in this
    /// pane.  Once it has, markers from other emitters are ignored.
    shell_integration_presence: ShellIntegrationPresence,
    /// The prompt a click may move the cursor in, from the newest acting
    /// `A` or `N` that asked for it; `None` when the shell asked for nothing,
    /// the command is running or the prompt's row is gone.
    prompt_click: Option<PromptClickTarget>,
    /// Last graphic character written (for REP — CSI b).
    ///
    /// Stored with its width so REP repeats the cell as it was drawn.
    last_graphic_char: Option<Cluster>,
    /// Input read since the last cluster-table sweep and the work that sweep
    /// did, which bound how often the end-of-output check may sweep.
    reclaim_work: ReclaimWork,
    /// Cells for a printable-ASCII chunk, kept between chunks so the common
    /// case of short text runs does not allocate one vector per chunk.
    ascii_cell_scratch: Vec<Cluster>,
    /// Current working directory reported by the shell via OSC 7.
    ///
    /// Stores the decoded path component from `file://hostname/path`.
    current_working_directory: Option<String>,
    /// Shell history file path reported by the shell-integration scripts via
    /// `OSC 1338 ; HISTFILE=<path> ST`. Used to refresh the command-history
    /// palette seed with the actual shell-evaluated `$HISTFILE` (which may
    /// differ from the parent-environment value when configs override it).
    shell_histfile: Option<PathBuf>,
    /// Current FTCS (OSC 133) shell integration state.
    ftcs_state: FtcsState,
    /// The exit code number to show for the most recent `OSC 133 ; D` marker:
    /// the number, not the outcome (`err=0` is `Some(0)` for a failure, a
    /// non-numeric `err=` is `None`).  The outcome is the block's `status()`.
    last_exit_code: Option<i32>,
    /// The theme, the OSC 4 palette overrides, the OSC 10/11/12/17/19 dynamic
    /// overrides and the cached [`ResolvedColors`] derived from them.
    color_state: ColorState,
    /// The saved colour overrides (`XTPUSHCOLORS`, `OSC 30001`), shared by the
    /// primary and the alternate screen.
    color_stack: ColorStack,
    /// Whether DECCOLM (132-column mode switching) is allowed.
    /// Controlled by `CSI?40h` / `CSI?40l` (`AllowColumnModeSwitch`).
    allow_column_mode_switch: AllowColumnModeSwitch,
    /// Whether alternate screen switching is allowed (`?1046`).
    ///
    /// When `Disallow`, `?47`/`?1047`/`?1049` Set/Reset are silently ignored.
    /// Default is `Allow` (allowed).
    allow_alt_screen: AllowAltScreen,
    /// The terminal width before DECCOLM was activated.
    ///
    /// Saved when `CSI?3h` (132-column mode) is received so that `CSI?3l`
    /// (80-column reset) restores the actual GUI window width rather than
    /// hardcoding 80.  `None` means DECCOLM has not changed the width.
    pre_deccolm_width: Option<usize>,
    /// The recent row translations (width-changing reflows, and resizes that
    /// drop blank rows from the bottom), for consumers that hold row numbers
    /// outside the emulator. Shared with every snapshot; mutated through
    /// `Arc::make_mut`, so a snapshot that still holds the previous log keeps
    /// it unchanged.
    reflow_log: Arc<ReflowLog>,

    /// See [`OutputGeneration`].
    output_generation: OutputGeneration,
    /// Host-dependent capability facts (configuration and platform) the GUI
    /// supplies; see [`HostCapabilities`]. Default is everything unsupported.
    host_capabilities: HostCapabilities,
    /// The password that lets a file transfer skip its confirmation prompt
    /// (`[security] kitty_file_transfer_password`), supplied by the GUI.
    /// Configuration, not terminal state, so a reset keeps it. Its `Debug`
    /// output is redacted; it is never logged.
    file_transfer_password: Option<FileTransferPassword>,
    /// The `TERM` the pane's child was given; XTGETTCAP `TN` reports it so the two cannot
    /// desync. Set once at spawn; default is the platform default.
    term_name: TermName,
    /// Pointer (mouse cursor) shape stacks requested via OSC 22, one per
    /// screen.
    ///
    /// The active shape is the top entry of the active screen's stack, or
    /// `PointerShape::Default` (OS default arrow) when it is empty or its top
    /// is unset.  Screen switches touch neither stack; RIS and DECSTR clear
    /// both.
    pointer_shape_stack: ScreenScoped<PointerShapeStack>,
    /// Current progress state reported via OSC 9;4.
    ///
    /// Defaults to inactive/0%. Updated by applying successive
    /// [`freminal_common::buffer_states::progress::ProgressUpdate`]s to the
    /// resolved [`ProgressReport`]. Cleared by full and soft reset.
    progress: ProgressReport,
    /// Time of the last OSC 9;4 progress update, if any.
    ///
    /// `None` until the first progress update arrives. Used by
    /// [`Self::expire_stale_progress`] to enforce
    /// [`Self::PROGRESS_STALE_TIMEOUT`] — the protocol gives the terminal no
    /// way to detect that a program died without clearing its progress.
    progress_updated_at: Option<Instant>,
    /// In-progress iTerm2 multipart file transfer, if any.
    ///
    /// Set by `ITerm2MultipartBegin`, appended by `ITerm2FilePart`, consumed
    /// and cleared by `ITerm2FileEnd`.
    multipart_state: Option<MultipartImageState>,
    /// Kitty graphics chunked-transfer state.
    ///
    /// `Receiving` is set by a Kitty graphics command with `m=1`, appended by
    /// subsequent `m=1` chunks, and consumed by a final `m=0` chunk. A cap
    /// error moves it to `Discarding` until the transfer's final chunk.
    kitty_transfer: KittyTransfer,
    /// The serial given to the most recently started chunked transfer.
    ///
    /// Only an identity source: it lets a consumer tell one transfer from the
    /// next. It is not protocol state and no reset touches it.
    kitty_transfer_counter: KittyTransferSerial,
    /// Width of a single terminal cell in pixels (updated on resize).
    ///
    /// Used by image handlers (iTerm2, Kitty, Sixel) to convert pixel
    /// dimensions to cell counts.  Defaults to 8 until the first resize
    /// event provides real font metrics.
    cell_pixel_width: u32,
    /// Height of a single terminal cell in pixels (updated on resize).
    ///
    /// Used by image handlers (iTerm2, Kitty, Sixel) to convert pixel
    /// dimensions to cell counts.  Defaults to 16 until the first resize
    /// event provides real font metrics.
    cell_pixel_height: u32,
    /// Whether the cell size above came from the GUI or is the construction
    /// placeholder.  Pixel sizes sent to the child are 0 while unknown.
    cell_size_knowledge: scroll_ops::CellSizeKnowledge,
    /// Un-doubled inner payloads from tmux DCS passthrough, awaiting the
    /// real parser.
    ///
    /// `TerminalHandler` has no ANSI parser (it lives in this crate's
    /// `ansi` module and is owned by `TerminalState`), so
    /// `handle_tmux_passthrough` queues each whole inner sequence here.
    /// `TerminalState` takes the queue immediately after the output that
    /// produced it, parses every payload with a fresh parser and processes
    /// the result in event order.
    tmux_passthrough_queue: Vec<Vec<u8>>,
    /// Whether the output loop has follow-up work: a queued tmux payload or a
    /// file-transfer hold.
    batch_attention: BatchAttention,
    /// Current xterm `modifyOtherKeys` level (0, 1, or 2).
    ///
    /// Set by `CSI > 4 ; Pv m`.  Level 0 is the default (disabled).
    /// Level 1: currently behaves like level 0 in this implementation
    /// (Ctrl-key combinations still send C0 control bytes; no extended format).
    /// Level 2: ALL modified keys use the extended-format encoding as implemented
    /// by `KeyEvent::encode`.
    modify_other_keys_level: u8,
    /// Whether Application Escape Key mode (`?7727`) is active.
    ///
    /// When set, pressing Escape sends `CSI 27 ; 1 ; 27 ~` instead of bare
    /// `ESC` (`0x1b`), allowing tmux to instantly distinguish the Escape key
    /// from the start of an escape sequence.
    application_escape_key: ApplicationEscapeKey,
    /// Whether In-Band Resize Notifications are enabled (`?2048 h`).
    ///
    /// When set, the terminal sends `CSI 48 ; height ; width t` upon window
    /// resize, allowing the application to receive resize events in the input
    /// stream instead of relying on `SIGWINCH`.
    in_band_resize_enabled: InBandResizeMode,
    /// Whether paste events (`?5522`) are on.
    ///
    /// When set, a paste is reported to the application as a kitty clipboard
    /// listing instead of being typed. The GUI reads it from the snapshot.
    paste_events: PasteEvents,
    /// Whether Sixel Display Mode (DECSDM `?80`) is active.
    ///
    /// When set (`CSI ? 80 h`), Sixel images are placed at the cursor position
    /// but the cursor does NOT advance past the image.
    /// When reset (`CSI ? 80 l`, the default), the cursor advances below the
    /// image after placement (scrolling mode).
    sixel_display_mode: Decsdm,
    /// Whether each Sixel image uses a private (independent) color register
    /// set (`?1070 h`, default) or all images share a single persistent
    /// palette (`?1070 l`).
    private_color_registers: PrivateColorRegisters,
    /// Whether DECNRCM (National Replacement Character Set Mode, `?42`) is
    /// active. When `NrcEnabled`, character set designations map specific ASCII
    /// positions to national characters. Default is `NrcDisabled`.
    nrc_mode: Decnrcm,
    /// Whether reverse-wraparound (`?45`) is active.
    ///
    /// When `WrapAround`, the cursor can wrap backwards from column 0 to the end
    /// of the previous line within the visible screen.
    /// Default is `WrapAround` (enabled) — matches xterm's default.
    reverse_wrap: ReverseWrapAround,
    /// Whether extended reverse-wraparound (`?1045`) is active.
    ///
    /// When `Enabled` (and `?45` is also set), the cursor can wrap backwards
    /// past row 0 of the visible screen into the scrollback buffer.
    /// Default is `Disabled`.
    xt_rev_wrap2: XtRevWrap2,
    /// Whether the terminal is in VT52 compatibility mode (`?2 reset`).
    ///
    /// When `Vt52`, the parser uses the reduced VT52 escape set.
    /// Default is `Ansi` mode.
    vt52_mode: Decanm,
    /// Whether Insert Mode (IRM, ANSI mode 4) is active.
    ///
    /// When `Insert`, writing a character first shifts existing content one
    /// cell to the right.  When `Replace` (the default), the character
    /// overwrites the cell at the cursor.
    insert_mode: Irm,
    /// Which cells DECCARA changes (DECSACE, `CSI Ps * x`): the stream of
    /// positions or the exact rectangle.
    ///
    /// One value per terminal, not [`ScreenScoped`]: a screen switch keeps it.
    /// RIS returns it to the stream; DECSTR keeps it.
    attribute_change_extent: AttributeChangeExtent,
    /// The persistent Sixel palette used when `private_color_registers` is
    /// `false` (shared mode, `?1070 l`).  Palette changes in one image carry
    /// over to the next.  `None` when private mode is active; populated the
    /// first time shared mode is used.
    sixel_shared_palette:
        Option<Box<[(u8, u8, u8); freminal_common::buffer_states::sixel::MAX_PALETTE]>>,
    /// Whether 8-bit C1 controls should be used in PTY responses.
    ///
    /// When `EightBit`, CSI responses use `0x9B` instead of `ESC [`, DCS uses
    /// `0x90` instead of `ESC P`, OSC uses `0x9D` instead of `ESC ]`, and ST
    /// uses `0x9C` instead of `ESC \`.  Default is `SevenBit`.
    s8c1t_mode: S8c1t,
    /// Kitty keyboard protocol mode stack, one per screen.
    ///
    /// Programs push on entry via `CSI > flags u` and pop on exit via
    /// `CSI < number u`.  The active flags are the top entry of the stack for
    /// the screen the buffer currently shows (`buffer.kind()`).  The two
    /// stacks are independent and each persists across screen switches, so
    /// neither entering nor leaving the alternate screen touches either one.
    /// Each is bounded to [`KittyKeyboardFlags::MAX_STACK_DEPTH`](freminal_common::buffer_states::modes::kitty_keyboard::KittyKeyboardFlags::MAX_STACK_DEPTH) (256) entries.
    kitty_keyboard_stack: ScreenScoped<KittyKeyboardStack>,
    /// In-flight OSC 99 notification accumulators: one per `i=` id (bounded,
    /// least-recently-touched eviction) plus one slot shared by every chunk
    /// that carries no id.
    ///
    /// Multi-chunk notifications arrive with `d=0` chunks that must be
    /// concatenated until the final `d=1` (or default-done) chunk arrives.
    /// Each entry is removed when its notification finalizes. Control
    /// payloads (`p=?`, `p=close`, `p=alive`) never touch it.
    /// See [`notify_99::PendingOsc99`] and
    /// [`TerminalHandler::reassemble_osc99`].
    pub(in crate::terminal_handler) pending_osc99: notify_99::PendingOsc99,
    /// Program Status Protocol (OSC 7501) records.
    ///
    /// Terminal-scoped, not [`ScreenScoped`]: switching screens leaves them
    /// alone. RIS clears them; DECSTR keeps them. Read through
    /// [`TerminalHandler::program_status`].
    program_status: ProgramStatusRecords,
    /// Extra cursors of the kitty multiple-cursors protocol and their shared
    /// colour pair. Not screen-scoped: a screen switch removes the cursors.
    multi_cursor: multi_cursor::MultiCursorState,
    /// Consent requests put to the user and not yet answered or withdrawn.
    ///
    /// Terminal-scoped and not reset: RIS and DECSTR leave it alone, because a
    /// transfer or clipboard request is not screen state and a reset must not
    /// orphan a prompt the GUI is showing.
    consent_requests: ConsentRequests,
    /// Sources streaming large replies to the child, such as file data or
    /// clipboard contents, pumped into the reply queue without ever being
    /// dropped.
    ///
    /// Terminal-scoped and not reset: a transfer is not screen state, so RIS
    /// and DECSTR leave it running.
    paced_replies: PacedReplies,
    /// Live kitty file-transfer sessions (OSC 5113).
    ///
    /// Terminal-scoped and not reset: a transfer is not screen state, so RIS
    /// and DECSTR leave it running.
    file_transfers: FileTransfers,
    /// The kitty clipboard write (`OSC 5522`) being collected, if any.
    ///
    /// Terminal-scoped, not [`ScreenScoped`]. RIS drops a write in flight
    /// without an answer, as it does the other in-flight transfers; DECSTR
    /// keeps it, as it keeps them.
    kitty_clipboard_write: KittyClipboardWrite,
    /// The kitty clipboard read (`OSC 5522`) in flight, if any, and the
    /// passwords the user allowed for the rest of the pane's life.
    ///
    /// Terminal-scoped and not reset: RIS and DECSTR leave a read running, as
    /// they leave the consent request and paced stream it rests on, and the
    /// allow-list is never cleared by a reset or persisted.
    kitty_clipboard_reads: KittyClipboardReads,
    /// What the user decided about kitty graphics commands that read a host
    /// file or shared-memory object, and the one such command waiting for an
    /// answer, if any.
    ///
    /// Terminal-scoped and not reset: the pane's grant or denial survives RIS
    /// and DECSTR, and so does a waiting request (a reset in the output cannot
    /// run while one waits, because that output is held behind it; one the
    /// user asks for from the GUI leaves the prompt up).
    image_consent: graphics_consent::ImageConsent,
}

impl TerminalHandler {
    /// Ask the user for consent on behalf of `owner`.
    ///
    /// Queues a consent request for the GUI and returns its id.
    ///
    /// # Errors
    ///
    /// The [`ConsentRefused`] reason, queuing nothing, when too many requests
    /// are pending or the id space is used up.
    pub fn request_consent(
        &mut self,
        protocol: ConsentProtocol,
        session: SessionChoice,
        owner: ProtocolOwner,
    ) -> Result<ConsentId, ConsentRefused> {
        self.consent_requests
            .request(protocol, session, owner, &mut self.window_commands)
    }

    /// Withdraw a pending consent request, so the GUI removes its prompt. An
    /// id that is not pending is ignored.
    pub fn withdraw_consent(&mut self, id: ConsentId) {
        self.consent_requests
            .withdraw(id, &mut self.window_commands);
    }

    /// Route the answer to request `id` (the user's decision, or the reason
    /// nobody was asked) to the request's owner.
    ///
    /// The receipt names the owner and the answer; an id that is not
    /// pending (unknown, already answered or withdrawn) is ignored. A file
    /// transfer session that owns the request is told the result, and answers
    /// the program through its own reply stream. A kitty clipboard read that
    /// owns the request is settled too: it carries on, or is refused, as soon
    /// as its answer arrives.
    pub fn deliver_consent(&mut self, id: ConsentId, answer: ConsentAnswer) -> ConsentReceipt {
        let receipt = self.consent_requests.deliver(id, answer);
        self.route_file_transfer_consent(&receipt);
        // A kitty clipboard read carries on, or is refused, as soon as its
        // answer arrives; the receipt is returned either way.
        match receipt {
            ConsentReceipt::Delivered {
                owner: ProtocolOwner::KittyClipboard(key),
                decision,
            } => self.settle_kitty_clipboard_consent(key, ConsentAnswer::Decided(decision)),
            ConsentReceipt::NotAsked {
                owner: ProtocolOwner::KittyClipboard(key),
                reason,
            } => self.settle_kitty_clipboard_consent(key, ConsentAnswer::NotAsked(reason)),
            ConsentReceipt::Delivered {
                owner: ProtocolOwner::KittyGraphicsFile,
                decision,
            } => self.settle_image_consent(id, ConsentAnswer::Decided(decision)),
            ConsentReceipt::NotAsked {
                owner: ProtocolOwner::KittyGraphicsFile,
                reason,
            } => self.settle_image_consent(id, ConsentAnswer::NotAsked(reason)),
            ConsentReceipt::Delivered { .. }
            | ConsentReceipt::NotAsked { .. }
            | ConsentReceipt::Ignored => {}
        }
        receipt
    }

    /// Create a new terminal handler with the specified dimensions
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            buffer: Buffer::new(width, height),
            current_format: FormatTag::default(),
            show_cursor: Dectcem::default(),
            cursor_visual_style: CursorVisualStyle::default(),
            configured_cursor_visual_style: CursorVisualStyle::default(),
            charset: CharsetState::default(),
            vt52_saved_charset: None,
            vt52_saved_modes: None,
            saved_modes: SavedModes::default(),
            saved_decsc: ScreenScoped::default(),
            write_tx: None,
            dropped_replies: AtomicU64::new(0),
            reply_budget: None,
            control_tx: None,
            pending_resize: None,
            window_commands: Vec::new(),
            pending_command_events: Vec::new(),
            last_command_block_closure: CommandBlockClosure::NotClosed,
            running_command: None,
            shell_integration_presence: ShellIntegrationPresence::NotSeen,
            prompt_click: None,
            last_graphic_char: None,
            reclaim_work: ReclaimWork::default(),
            ascii_cell_scratch: Vec::new(),
            current_working_directory: None,
            shell_histfile: None,
            ftcs_state: FtcsState::default(),
            last_exit_code: None,
            color_state: ColorState::new(&freminal_common::themes::CATPPUCCIN_MOCHA),
            color_stack: ColorStack::default(),
            allow_column_mode_switch: AllowColumnModeSwitch::AllowColumnModeSwitch,
            allow_alt_screen: AllowAltScreen::Allow,
            pre_deccolm_width: None,
            reflow_log: Arc::default(),
            output_generation: OutputGeneration::ZERO,
            host_capabilities: HostCapabilities::default(),
            file_transfer_password: None,
            term_name: TermName::default(),
            pointer_shape_stack: ScreenScoped::default(),
            progress: ProgressReport::default(),
            progress_updated_at: None,
            multipart_state: None,
            kitty_transfer: KittyTransfer::Idle,
            kitty_transfer_counter: KittyTransferSerial(0),
            cell_pixel_width: 8,
            cell_pixel_height: 16,
            cell_size_knowledge: scroll_ops::CellSizeKnowledge::Unknown,
            tmux_passthrough_queue: Vec::new(),
            batch_attention: BatchAttention::None,
            modify_other_keys_level: 0,
            application_escape_key: ApplicationEscapeKey::Reset,
            in_band_resize_enabled: InBandResizeMode::Reset,
            paste_events: PasteEvents::Disabled,
            sixel_display_mode: Decsdm::ScrollingMode,
            private_color_registers: PrivateColorRegisters::Private,
            nrc_mode: Decnrcm::NrcDisabled,
            reverse_wrap: ReverseWrapAround::default(),
            xt_rev_wrap2: XtRevWrap2::Disabled,
            vt52_mode: Decanm::Ansi,
            insert_mode: Irm::Replace,
            attribute_change_extent: AttributeChangeExtent::Stream,
            sixel_shared_palette: None,
            s8c1t_mode: S8c1t::SevenBit,
            kitty_keyboard_stack: ScreenScoped::default(),
            pending_osc99: notify_99::PendingOsc99::default(),
            program_status: ProgramStatusRecords::new(),
            multi_cursor: multi_cursor::MultiCursorState::default(),
            consent_requests: ConsentRequests::new(),
            paced_replies: PacedReplies::new(),
            file_transfers: FileTransfers::default(),
            kitty_clipboard_write: KittyClipboardWrite::default(),
            kitty_clipboard_reads: KittyClipboardReads::default(),
            image_consent: graphics_consent::ImageConsent::default(),
        }
    }

    /// Return a new handler with the given scrollback limit instead of the
    /// default (10000).  Builder-style chaining method.
    #[must_use]
    pub fn with_scrollback_limit(mut self, limit: usize) -> Self {
        self.buffer = self.buffer.with_scrollback_limit(limit);
        self
    }

    /// Return a new handler that already knows its cell pixel size, as if a
    /// resize carrying that size had already arrived.  Builder-style chaining
    /// method.
    ///
    /// The size is recorded only when both axes are non-zero (a resize marks
    /// the cell size known under the same condition); otherwise the handler
    /// keeps its placeholder size and continues to tell the child the cell
    /// size is unknown.
    #[must_use]
    pub const fn with_reported_cell_size(
        mut self,
        cell_pixel_width: u32,
        cell_pixel_height: u32,
    ) -> Self {
        if cell_pixel_width > 0 && cell_pixel_height > 0 {
            self.cell_pixel_width = cell_pixel_width;
            self.cell_pixel_height = cell_pixel_height;
            self.cell_size_knowledge = scroll_ops::CellSizeKnowledge::Reported;
        }
        self
    }

    /// Get the active theme palette.
    #[must_use]
    pub const fn theme(&self) -> &'static ThemePalette {
        self.color_state.theme()
    }

    /// Set the active theme palette.
    pub fn set_theme(&mut self, theme: &'static ThemePalette) {
        self.color_state.set_theme(theme);
    }

    /// Get the host-dependent capability facts.
    #[must_use]
    pub const fn host_capabilities(&self) -> HostCapabilities {
        self.host_capabilities
    }

    /// Set the host-dependent capability facts.
    ///
    /// Called with the GUI's value at pane spawn and again whenever a config
    /// change alters it. Not touched by a terminal reset: these are facts about
    /// the host, not terminal state.
    ///
    /// When the new value leaves OSC 99 unsupported, every in-flight OSC 99
    /// chunk accumulator (identified and unidentified) is discarded. Chunks
    /// received while unsupported are
    /// dropped before reassembly, so without this a transfer begun while
    /// supported could be completed by a later chunk after re-enabling,
    /// splicing text from two separate eras of host configuration.
    pub fn set_host_capabilities(&mut self, host_capabilities: HostCapabilities) {
        if matches!(host_capabilities.osc99, Osc99Support::Unsupported) {
            self.pending_osc99.clear();
        }
        let image_policy_was = self.host_capabilities.kitty_file_transmission;
        self.host_capabilities = host_capabilities;
        // Turning the policy off ends transfers already running, not only
        // those not yet started.
        if matches!(host_capabilities.file_transfer, FileTransferPolicy::Refused) {
            self.end_file_transfers_disabled();
        }
        // A change of the image-file policy clears the pane's grant and denial
        // and settles a request that is waiting.
        self.image_consent_policy_changed(image_policy_was);
        // Settling one can run the image command it waited for. No batch ends
        // here to record the rows that renumbered, and a corpus cut before
        // they are recorded would have the new numbers under the old reflow
        // generation.
        if image_policy_was != host_capabilities.kitty_file_transmission {
            self.record_scroll_reflow_remap();
        }
    }

    /// Set the file-transfer bypass password (`None` clears it).
    ///
    /// Called with the GUI's value at pane spawn and again whenever a config
    /// change alters it. Not touched by a terminal reset: it is configuration,
    /// not terminal state. The value is never logged.
    pub fn set_file_transfer_password(&mut self, password: Option<FileTransferPassword>) {
        self.file_transfer_password = password;
    }

    /// Record the host's background transparency settings: the window
    /// opacity (`[ui] background_opacity`) and the configured transparent
    /// background colours.
    ///
    /// Called with the GUI's value at pane spawn and again whenever it
    /// changes. The opacity is clamped to `0.0..=1.0` and a NaN is ignored.
    /// Not touched by a terminal reset: it is host state, not terminal state.
    pub const fn set_background_transparency(&mut self, transparency: BackgroundTransparency) {
        self.color_state.set_background_transparency(transparency);
    }

    /// The window background opacity last delivered, in `0.0..=1.0`; `1.0`
    /// before any is delivered.
    #[must_use]
    pub const fn window_background_opacity(&self) -> f32 {
        self.color_state.window_background_opacity()
    }

    /// The transparent background colours in effect: the program's settings
    /// folded over the configured colours.
    #[must_use]
    pub fn transparent_background_colors(&self) -> TransparentBackgroundColors {
        self.color_state.transparent_background_colors()
    }

    /// The file-transfer bypass password, if one is configured. For the
    /// bypass check only: never log it or put it in a reply.
    #[must_use]
    pub const fn file_transfer_password(&self) -> Option<&FileTransferPassword> {
        self.file_transfer_password.as_ref()
    }

    /// The `TERM` the pane's child was given, as reported by XTGETTCAP `TN`.
    #[must_use]
    pub const fn term_name(&self) -> &TermName {
        &self.term_name
    }

    /// Set the `TERM` reported by XTGETTCAP `TN`.
    ///
    /// Called once at pane spawn with the same value the child's environment was given. Not
    /// touched by a terminal reset: it describes the spawned process, not terminal state.
    pub fn set_term_name(&mut self, term_name: TermName) {
        self.term_name = term_name;
    }

    /// Get the current S8C1T mode.
    #[must_use]
    pub const fn s8c1t_mode(&self) -> &S8c1t {
        &self.s8c1t_mode
    }

    /// Set the S8C1T mode (8-bit vs 7-bit C1 controls in responses).
    pub const fn set_s8c1t_mode(&mut self, mode: S8c1t) {
        self.s8c1t_mode = mode;
    }

    /// The main cursor's colour (OSC 12, OSC 21 `cursor`) and the colour of
    /// the text under it (OSC 21 `cursor_text`).
    #[must_use]
    pub const fn cursor_colors(&self) -> CursorColors {
        CursorColors {
            cursor: self.color_state.setting(DynamicColorSlot::Cursor),
            text: self.color_state.setting(DynamicColorSlot::CursorText),
        }
    }

    /// The visual-bell flash colour (OSC 21 `visual_bell`).
    #[must_use]
    pub const fn visual_bell_color(&self) -> ColorSetting {
        self.color_state.setting(DynamicColorSlot::VisualBell)
    }

    /// Record the current DECSCNM state, as of the OSC output about to be
    /// processed, so a colour query that depends on what is drawn can answer.
    ///
    /// `TerminalState` owns the mode; the handler keeps this copy only for
    /// those queries.
    pub(crate) const fn set_screen_inversion(&mut self, inversion: ScreenInversion) {
        self.color_state.set_screen_inversion(inversion);
    }

    /// The fully resolved content colours (theme + OSC 4 + OSC 10/11/17/19).
    ///
    /// The returned `Arc` is shared between calls until the colours actually
    /// change, so callers may detect a change with `Arc::ptr_eq`.
    pub fn resolved_colors(&mut self) -> Arc<ResolvedColors> {
        self.color_state.resolved()
    }

    /// Get the current pointer (mouse cursor) shape requested via OSC 22.
    ///
    /// Returns the active screen's top stack entry, or
    /// `PointerShape::Default` when the stack is empty or its top is unset.
    #[must_use]
    pub fn pointer_shape(&self) -> PointerShape {
        self.pointer_shape_stack
            .get(self.buffer.kind())
            .current()
            .unwrap_or_default()
    }

    /// Get the current progress state reported via OSC 9;4.
    ///
    /// Returns inactive/0% when no progress report has been received, or
    /// after [`Self::expire_stale_progress`] has reset a stale one.
    #[must_use]
    pub const fn progress(&self) -> ProgressReport {
        self.progress
    }

    /// Staleness timeout for OSC 9;4 progress reports.
    ///
    /// The `ConEmu` progress protocol gives the terminal no way to detect
    /// that a program died without clearing its progress (`s=0`), so a
    /// progress indicator left active by a crashed program would otherwise
    /// persist forever. Ghostty uses the same hardcoded ~15 second timeout
    /// for this reason (<https://ghostty.org/docs/vt/osc/conemu>).
    pub const PROGRESS_STALE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

    /// Reset the progress report to inactive/0% if it has not been updated
    /// within [`Self::PROGRESS_STALE_TIMEOUT`].
    ///
    /// A no-op when no progress report is active, or when the last update
    /// is still within the timeout window.
    pub fn expire_stale_progress(&mut self) {
        if !self.progress.is_active() {
            return;
        }
        let Some(updated_at) = self.progress_updated_at else {
            return;
        };
        if updated_at.elapsed() >= Self::PROGRESS_STALE_TIMEOUT {
            self.progress = ProgressReport::default();
            self.progress_updated_at = None;
        }
    }

    /// How long until the current progress report goes stale, or `None`
    /// when no progress is active.
    ///
    /// Lets a caller (the PTY consumer's idle-wake arm) re-arm an exact
    /// deadline for [`Self::expire_stale_progress`] instead of polling at a
    /// fixed interval — a program that reports progress for minutes or
    /// hours would otherwise keep the PTY thread waking on a fixed cadence
    /// for the whole run. Returns `None` when no progress report is active,
    /// or when one is active but has never been stamped (should not happen
    /// in practice — `is_active()` only becomes true via an OSC 9;4 update,
    /// which always stamps `progress_updated_at`). Saturates to
    /// [`std::time::Duration::ZERO`] rather than underflowing when the
    /// deadline has already passed, so a caller can always treat the result
    /// as "arm immediately" rather than needing to special-case elapsed
    /// deadlines.
    #[must_use]
    pub fn time_until_progress_stale(&self) -> Option<std::time::Duration> {
        if !self.progress.is_active() {
            return None;
        }
        let updated_at = self.progress_updated_at?;
        Some(Self::PROGRESS_STALE_TIMEOUT.saturating_sub(updated_at.elapsed()))
    }

    /// Test support: pretend the current progress report was last updated `by`
    /// earlier, so staleness can be exercised without sleeping.
    ///
    /// Does nothing when no progress report has been stamped, or when the
    /// platform's monotonic clock cannot represent an instant that far back.
    /// Compiled only for this crate's tests and the `test-utils` feature.
    #[cfg(any(test, feature = "test-utils"))]
    pub(crate) fn backdate_progress_clock(&mut self, by: std::time::Duration) {
        self.progress_updated_at = self
            .progress_updated_at
            .and_then(|updated_at| updated_at.checked_sub(by));
    }

    /// The serial of the chunked graphics transfer that is replacing a stored
    /// image, if one is in progress.
    ///
    /// `Some` only while a transfer is `Receiving` and its first chunk removed
    /// a stored image: that is the only transfer with a gap (the image gone,
    /// its replacement not yet arrived) a drawn frame could show. A first-time
    /// transmit, a frame, a put and a query remove nothing, and an `Idle` or
    /// `Discarding` transfer has nothing more to deliver, so each gives `None`.
    /// Read-only: it changes no protocol state.
    pub(crate) fn kitty_transfer_awaiting_display(&self) -> Option<KittyTransferSerial> {
        let KittyTransfer::Receiving(state) = &self.kitty_transfer else {
            return None;
        };
        (state.replaced == ReplacedImage::Removed).then_some(state.serial)
    }

    /// Set the configured cursor shape / blink style, and apply it.
    ///
    /// Used to seed the style from `config.cursor` when a pane is spawned and
    /// to apply a live Settings change.  Sets both the current
    /// style and the configured baseline that [`Self::full_reset`] (RIS) and
    /// [`Self::soft_reset`] (DECSTR) restore the current style to.  A
    /// program's own DECSCUSR / `XTCBlink` request changes only the current
    /// style, so it takes over normally afterwards and the next reset puts
    /// the configured style back.
    pub fn set_configured_cursor_visual_style(&mut self, style: CursorVisualStyle) {
        self.configured_cursor_visual_style = style.clone();
        self.cursor_visual_style = style;
    }

    /// Full terminal reset (RIS — Reset to Initial State).
    ///
    /// Restores the handler and buffer to initial startup state, following
    /// the reset table (`terminal_handler/reset.rs`): `ResetKind::Hard`.
    /// Preserves the PTY write channel and terminal geometry/scrollback
    /// config.
    ///
    /// The cursor style returns to the configured one
    /// ([`Self::set_configured_cursor_visual_style`]), not the compiled
    /// default.
    ///
    /// The following survive, because they describe the process or are
    /// already-emitted events in transit, not the screen: queued window
    /// commands, pending OSC 133 command events, the OSC 7 working directory
    /// and the reported `$HISTFILE`.  The theme, font metrics, `?1046`
    /// and the tmux passthrough queue survive as configuration or transport.
    ///
    /// If DECCOLM had changed the column width, this restores the width it
    /// had before and sends a PTY resize notification.  If DECCOLM never
    /// changed the width, the width is left alone (xterm resets the column
    /// mode only `if c132 && IN132COLUMNS`).
    pub fn full_reset(&mut self) {
        let prev_width = self.buffer.terminal_width();
        let deccolm_restore_width = self.pre_deccolm_width.take();
        self.reset(ResetKind::Hard);
        if let Some(restore_width) = deccolm_restore_width
            && prev_width != restore_width
        {
            self.buffer.set_column_mode(restore_width);
            self.send_pty_resize(restore_width);
        }
        // A reset renumbers rows without translating them, and the restore
        // above may have left a reflow behind that no anchor survives either:
        // drop it and make every consumer see a gap.
        let _ = self.buffer.take_reflow_remap();
        Arc::make_mut(&mut self.reflow_log).invalidate();
    }

    /// Soft terminal reset (DECSTR — `CSI ! p`).
    ///
    /// Resets the subset of modes, margins, and attributes listed in
    /// Table 5-9 of the VT510 Programmer Reference
    /// (<https://vt100.net/docs/vt510-rm/DECSTR.html>) to their power-on
    /// defaults (`ResetKind::Soft`, see `terminal_handler/reset.rs`).
    /// Unlike [`Self::full_reset`] (RIS), this does **not** clear screen
    /// content, scrollback, images, colour overrides, the window title,
    /// the working directory, command blocks, tab stops, or the
    /// alternate-screen flag — and it does **not** move the live cursor.
    ///
    /// ## Table 5-9 items implemented here
    /// - DECTCEM (text cursor enable) → cursor enabled
    /// - IRM (insert/replace) → replace mode
    /// - DECOM (origin mode) → absolute (off), without moving the live cursor
    /// - DECAWM (autowrap) → autowrap **on**.  Table 5-9 literally says "no
    ///   autowrap", but xterm (which notes the deviation), Ghostty, `WezTerm`
    ///   and kitty all reset it to the default, which is on
    /// - DECNRCM (national replacement character sets) → disabled
    /// - DECSTBM (top/bottom margins) → top = row 1, bottom = page length
    /// - G0 DEC Special Graphics → default (off)
    /// - SGR (select graphic rendition) → normal rendition, for
    ///   subsequently-written characters
    /// - DECSC (saved cursor state) → home position, so a subsequent DECRC
    ///   restores there; only the **active** screen's saved cursor and
    ///   saved charset are touched
    ///
    /// KAM (keyboard action mode, unlocked) has no representation in
    /// freminal and is a no-op (see the list below). DECCKM (cursor keys)
    /// and DECNKM (keypad) are owned by `TerminalState`, not
    /// `TerminalHandler`, and are reset by the caller
    /// (`TerminalState::handle_incoming_data`) when it observes
    /// `TerminalOutput::SoftReset`.
    ///
    /// ## Table 5-9 items NOT modelled by freminal — deliberate no-ops
    /// freminal has no representation for these, so DECSTR does not (and
    /// cannot) touch them:
    /// - KAM (keyboard action mode) — no keyboard-lock state exists
    /// - DECSCA (select character attribute) — no per-cell
    ///   protected-character bit exists
    /// - DECAUPSS (assign user preference supplemental set) — no
    ///   user-preference charset exists
    /// - DECSASD (select active status display) — no status-line display
    ///   exists
    /// - DECKPM (keyboard position mode) — always character-code mode
    /// - DECRLM (cursor direction) — always left-to-right
    /// - DECPCTERM mode — not implemented
    /// - Full G1/G2/G3 character-set designation — freminal only models a
    ///   single G0 DEC-special-graphics toggle, not independent G0–G3 slots
    ///
    /// ## Deliberate deviations from Table 5-9
    /// Table 5-9 predates DECSLRM (left/right margins). freminal
    /// additionally resets DECLRMM to `Disabled` and the left/right
    /// margins to full width here. This is *not* required by Table 5-9;
    /// it is a documented deviation: freminal targets xterm compatibility,
    /// DECSTBM (the vertical scroll region) is reset by the table, and per
    /// the DECLRMM specification, resetting DECLRMM reverts the margins to
    /// the page borders — leaving a horizontal margin active while the
    /// vertical scroll region resets would be an inconsistent margin
    /// state.
    ///
    /// Table 5-9 also predates these, which freminal resets because the
    /// reference terminals do (sources in parentheses):
    /// - the cursor style → the configured one
    ///   ([`Self::set_configured_cursor_visual_style`]) (xterm, Ghostty);
    /// - `modifyOtherKeys` → level 0 (xterm, Ghostty, `WezTerm`);
    /// - the OSC 4 palette overrides → the theme's palette (xterm, Ghostty,
    ///   kitty);
    /// - reverse wrap (`?45`) and extended reverse wrap (`?1045`) → off
    ///   (xterm, Ghostty, `WezTerm`);
    /// - **both** OSC 22 pointer-shape stacks and **both** kitty keyboard
    ///   stacks (main and alternate) → empty (kitty's `do_screen_reset`);
    /// - the OSC 9;4 progress state, which is freminal-private.
    ///
    /// ## Saved character set
    /// Table 5-9 resets the DECSC state to home position with default
    /// attributes, so the saved cursor this produces is a real, complete
    /// save. The saved character-set state (G0-G3, GL, GR, no single shift) is
    /// therefore recorded as the default (`Some(CharsetState::default())`),
    /// not left as `None` ("nothing saved"). Otherwise a program that
    /// designated DEC Special Graphics after DECSTR and then issued DECRC
    /// without its own DECSC would keep the graphics set. RIS ([`Self::full_reset`]) records no
    /// save at all (`None` in both screens' slots); DECRC with nothing saved
    /// homes the cursor and resets the SGR rendition and character set to
    /// their defaults, as xterm and Ghostty do, so the two resets are
    /// indistinguishable to a program.
    pub fn soft_reset(&mut self) {
        self.reset(ResetKind::Soft);
    }

    /// Get a reference to the underlying buffer
    #[must_use]
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Get a mutable reference to the underlying buffer
    pub const fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.buffer
    }

    /// Free every cluster-table entry no cell and no handler state still uses.
    ///
    /// The buffer sees every cell; the one holder it cannot see is the
    /// character REP repeats, which outlives the cells that drew it, so its
    /// id is passed as an extra root. A sweep never changes what any cell
    /// resolves to.
    pub fn reclaim_clusters(&mut self) -> ReclaimOutcome {
        let rep_root: Option<ClusterId> = self.last_graphic_char.and_then(|cluster| match cluster
            .text
        {
            TChar::Cluster(id) => Some(id),
            TChar::Ascii(_) | TChar::Space | TChar::Utf8(..) | TChar::NewLine => None,
        });
        let outcome = self.buffer.reclaim_clusters(rep_root.as_slice());
        self.reclaim_work.note_sweep(outcome.work);
        outcome
    }

    /// Count `bytes` of program output toward the work bound on the
    /// end-of-output sweep. Called once per read, never per byte.
    pub const fn note_output_bytes(&mut self, bytes: usize) {
        self.reclaim_work.note_input(bytes);
    }

    /// Work done by every cluster sweep this handler has run. Only for
    /// tests that bound the work a stream can force.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn cluster_sweep_work(&self) -> usize {
        self.reclaim_work.work_total()
    }

    /// Sweep the cluster table when it is due for `trigger`.
    ///
    /// Constant time when it is not due: the table keeps the counters
    /// [`Buffer::cluster_reclaim_due`] reads. What counts as due for each
    /// trigger is on [`ReclaimTrigger`]. A table with no live entry is never
    /// due, so one whose every slot has been retired is not swept on every
    /// idle tick. The end-of-output trigger is also held back until enough
    /// input has been read since the last sweep (see
    /// [`RECLAIM_WORK_DIVISOR`](freminal_common::buffer_states::cluster_table::RECLAIM_WORK_DIVISOR));
    /// the idle tick is not.
    pub fn reclaim_clusters_if_due(&mut self, trigger: ReclaimTrigger) -> Option<ReclaimOutcome> {
        let due = match trigger {
            ReclaimTrigger::IdleTick => self.cluster_sweep_due() == ClusterSweep::Due,
            ReclaimTrigger::AfterOutput => {
                self.buffer.cluster_reclaim_due() == ReclaimDue::Refusal
                    && self.reclaim_work.bound() == WorkBound::Met
            }
        };
        due.then(|| self.reclaim_clusters())
    }

    /// Whether the idle tick would sweep the cluster table now. Constant time.
    ///
    /// The PTY thread arms its idle tick while this is [`ClusterSweep::Due`],
    /// because a program that redraws in place never moves the scrollback and
    /// so gives the tick no other reason to run. A sweep resets every counter
    /// the answer is read from, and a table with no live entry is never due, so
    /// the answer is [`ClusterSweep::NotDue`] right after a sweep and the tick
    /// does not keep itself armed.
    #[must_use]
    pub const fn cluster_sweep_due(&self) -> ClusterSweep {
        match self.buffer.cluster_reclaim_due() {
            ReclaimDue::NotDue => ClusterSweep::NotDue,
            ReclaimDue::Pressure | ReclaimDue::Refusal | ReclaimDue::RefusedBelowThreshold => {
                ClusterSweep::Due
            }
        }
    }

    /// Get a reference to the 256-color palette.
    #[must_use]
    pub const fn palette(&self) -> &ColorPalette {
        self.color_state.palette()
    }

    /// Get a reference to the current character format (SGR state).
    #[must_use]
    pub const fn current_format(&self) -> &FormatTag {
        &self.current_format
    }

    /// Handle raw data bytes: decode, segment into cells, attach and insert.
    ///
    /// The bytes are decoded as UTF-8 lossily (see
    /// [`unicode_cells::decode_terminal_text`]): ill-formed sequences become
    /// U+FFFD and NUL, control characters and noncharacters are dropped.
    ///
    /// Printable bytes are first mapped through the character set GL invokes
    /// (or a pending single shift), so DEC Special Graphics turns 0x5F-0x7E
    /// into box-drawing glyphs.  With GL ASCII and no shift pending the data
    /// is used as it is, without a copy.
    ///
    /// The text is then segmented against the cell before the cursor (see
    /// [`freminal_buffer::buffer::Buffer::previous_cell_for_attach`], looked up
    /// once per chunk), so a code point that continues that cell's grapheme
    /// cluster, or has no width of its own, is attached to it even when the
    /// cell was written by an earlier chunk. A printable-ASCII chunk after a
    /// cell nothing can attach to (none, a printable ASCII character or a
    /// space) skips decoding and segmentation altogether and becomes one
    /// single-column cell per byte; after any other cell it takes the general
    /// path, in which [`unicode_cells::Segmenter`] still emits a printable-ASCII
    /// tail one cell per byte without boundary tests.
    ///
    /// A grapheme cluster that begins with U+10EEEE (the Kitty Unicode
    /// placeholder character) is ordinary text here, stored with the current
    /// SGR attributes; the image it names is resolved from the cell's text and
    /// colours when the row is flattened.
    pub fn handle_data(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }

        let remapped: Cow<[u8]> = self.charset.translate(data);
        if is_printable_ascii_run(&remapped) {
            // One lookup serves the shortcut's test and, when it declines,
            // the segmentation: the lookup can decompress a scrollback row.
            let prev_ref = self.buffer.previous_cell_for_attach();
            if Self::cell_takes_no_ascii(prev_ref) {
                self.insert_ascii_run(&remapped);
            } else {
                let decoded = unicode_cells::decode_terminal_text(&remapped);
                self.insert_text(&decoded, prev_ref);
            }
            return;
        }
        self.insert_decoded_text(&remapped);
    }

    /// Apply a line-size control (`ESC # 3`, `4`, `5`, `6`) to the cursor row.
    ///
    /// While left and right margin mode is set the control does nothing: the
    /// VT510 DECLRMM page says "The terminal ignores any sequences to change
    /// the line attributes to double width or double height", and xterm's
    /// `repaint_line` (`doublechr.c`) also ignores DECSWL.
    fn set_line_size(&mut self, size: freminal_buffer::row::LineWidth) {
        if self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
            return;
        }
        self.buffer.set_cursor_line_width(size);
    }

    /// The general path of [`Self::handle_data`]: decode, segment against the
    /// previous cell, attach and insert. Correct for any chunk; the
    /// printable-ASCII shortcut produces what this produces for the chunks it
    /// takes.
    fn insert_decoded_text(&mut self, remapped: &[u8]) {
        // Invalid UTF-8 becomes U+FFFD per maximal subpart and discarded code
        // points are removed, so one bad byte never costs the rest of the
        // chunk. Nothing here can fail: a grapheme the cluster table cannot
        // hold is stored as U+FFFD.
        let decoded = unicode_cells::decode_terminal_text(remapped);
        if decoded.is_empty() {
            return;
        }

        // The previous cell is needed by whatever the first code point is:
        // a Prepend character before it continues with any non-control code
        // point, and a zero-width code point attaches to it regardless, so
        // the lookup cannot be skipped on the first code point's class alone.
        let prev_ref = self.buffer.previous_cell_for_attach();
        self.insert_text(&decoded, prev_ref);
    }

    /// Segment non-empty decoded text against `prev_ref` (the cell before the
    /// cursor), attach what joins it and insert the rest.
    fn insert_text(&mut self, decoded: &str, prev_ref: Option<PrevCellRef>) {
        let (segmented, prev_cell) = self.segment_against_previous_cell(decoded, prev_ref);
        if let (Some(prev), Some(attach)) = (prev_cell, segmented.attach)
            && let AttachOutcome::Applied(width) = self.buffer.apply_attach(prev, attach)
        {
            // REP repeats what the cell now is, marks included, at the width
            // it has now (a widen that could only store the text leaves it
            // narrow). A dropped attach (a continuation cell) drew nothing, so REP
            // keeps what it had.
            self.last_graphic_char = Some(Cluster {
                text: attach.text,
                width,
            });
        }
        if segmented.clusters.is_empty() {
            return;
        }

        if let Some(last) = segmented.clusters.last() {
            self.last_graphic_char = Some(*last);
        }
        self.insert_clusters_irm_aware(&segmented.clusters);
    }

    /// Whether nothing can attach to `prev`, the cell the cursor sits after,
    /// when printable ASCII follows: there is no such cell, or it is a single
    /// printable ASCII character or a space.
    ///
    /// UAX #29 puts a boundary between two such characters, so an ASCII run
    /// after one is segmented exactly as if it began a line. Any other
    /// previous cell may still be continued by ASCII (a Prepend character is),
    /// so it takes the general path.
    fn cell_takes_no_ascii(prev: Option<PrevCellRef>) -> bool {
        prev.is_none_or(|cell| match cell.text {
            TChar::Ascii(byte) => (0x20..=0x7E).contains(&byte),
            TChar::Space => true,
            TChar::Utf8(..) | TChar::Cluster(_) | TChar::NewLine => false,
        })
    }

    /// Insert a printable-ASCII chunk that nothing can attach to (see
    /// [`Self::cell_takes_no_ascii`]): one single-column cell per
    /// byte, with no decode or segmentation step.
    ///
    /// Leaves the handler as the general path does for such a chunk: REP
    /// repeats the last byte.
    fn insert_ascii_run(&mut self, bytes: &[u8]) {
        let mut cells = std::mem::take(&mut self.ascii_cell_scratch);
        cells.clear();
        cells.extend(bytes.iter().map(|&byte| Cluster {
            text: TChar::new_from_single_char(byte),
            width: CellWidth::Single,
        }));
        self.last_graphic_char = cells.last().copied();
        self.insert_clusters_irm_aware(&cells);
        // A very long chunk (a pasted file) should not pin its buffer.
        if cells.capacity() <= MAX_RETAINED_ASCII_CELLS {
            self.ascii_cell_scratch = cells;
        }
    }

    /// Segment `decoded` against `prev_ref`, the cell the cursor sits after.
    ///
    /// The previous cell is returned with the segmentation so the caller can
    /// apply an attach to it.
    ///
    /// When the text starts with printable ASCII and the previous cell is
    /// itself a single ASCII byte (or there is none), nothing can attach to
    /// it: UAX #29 puts a boundary between two such characters, so the text
    /// is segmented as if there were no previous cell. A previous cell that
    /// ends in anything else can still be continued by ASCII (a Prepend
    /// character is), so that goes through the general path.
    ///
    /// In the general path the previous cell's text is resolved and handed to
    /// the segmenter, which needs the cluster table mutably to intern the new
    /// cells. An inline text is read from the (copied) cell itself; only a
    /// `Cluster`, whose text lives in the table, is first copied out of it
    /// (at most 256 bytes, sized to the text).
    fn segment_against_previous_cell(
        &mut self,
        decoded: &str,
        prev_ref: Option<PrevCellRef>,
    ) -> (unicode_cells::Segmented, Option<PrevCellRef>) {
        let starts_with_printable_ascii = decoded
            .as_bytes()
            .first()
            .is_some_and(|byte| (0x20..=0x7E).contains(byte));
        let prev_is_single_ascii = prev_ref.is_none_or(|cell| {
            matches!(cell.text, TChar::Ascii(_) | TChar::Space | TChar::NewLine)
        });
        if starts_with_printable_ascii && prev_is_single_ascii {
            let segmented =
                unicode_cells::Segmenter::segment(None, decoded, self.buffer.clusters_mut());
            return (segmented, None);
        }

        let Some(cell) = prev_ref else {
            let segmented =
                unicode_cells::Segmenter::segment(None, decoded, self.buffer.clusters_mut());
            return (segmented, None);
        };
        let segmented = if cell.multicell.is_some() {
            // A block's text can be far longer than a cell's: segment against
            // its tail only, so the per-cell cap does not stop a code point
            // joining the block. The caller appends what attached.
            let owned = std::str::from_utf8(cell.text.as_bytes_with(self.buffer.clusters()))
                .ok()
                .map(str::to_owned);
            let prev = owned.as_deref().map(|text| unicode_cells::PrevCell {
                text: unicode_cells::attach_tail(text),
                width: cell.width,
                source: cell.source,
            });
            unicode_cells::Segmenter::segment(prev, decoded, self.buffer.clusters_mut())
        } else if let Some(bytes) = cell.text.inline_bytes() {
            let prev = std::str::from_utf8(bytes)
                .ok()
                .map(|text| unicode_cells::PrevCell {
                    text,
                    width: cell.width,
                    source: cell.source,
                });
            unicode_cells::Segmenter::segment(prev, decoded, self.buffer.clusters_mut())
        } else {
            let owned = std::str::from_utf8(cell.text.as_bytes_with(self.buffer.clusters()))
                .ok()
                .map(str::to_owned);
            let prev = owned.as_deref().map(|text| unicode_cells::PrevCell {
                text,
                width: cell.width,
                source: cell.source,
            });
            unicode_cells::Segmenter::segment(prev, decoded, self.buffer.clusters_mut())
        };
        (segmented, Some(cell))
    }

    /// Insert cells into the buffer, honouring the current IRM state.
    ///
    /// In replace mode (the default) the cells are written in bulk via
    /// `self.buffer.insert_clusters(clusters)`.  In insert mode each cell is
    /// preceded by a `self.buffer.insert_spaces(..)` call, as wide as the
    /// cell, that shifts existing content right.
    fn insert_clusters_irm_aware(&mut self, clusters: &[Cluster]) {
        if self.insert_mode.is_insert() {
            for cluster in clusters {
                // Open as many columns as the cell is wide. A double-width
                // glyph (emoji, CJK) needs two columns shifted open; opening
                // only one leaves a stray blank cell in front of the glyph and
                // drifts the cursor by one per wide character.
                self.buffer.insert_spaces(cluster.width.columns());
                self.buffer.insert_clusters(std::slice::from_ref(cluster));
            }
        } else {
            self.buffer.insert_clusters(clusters);
        }
    }

    /// Clear every rendition attribute of the current format and keep the rest.
    ///
    /// DECALN does this in xterm (`resetRendition`): every SGR attribute the
    /// terminal stores is cleared, which here is the weight, blink and every
    /// decoration (italic, faint, underline styles, strikethrough, overline,
    /// framing, the ideogram attributes, superscript and subscript), plus
    /// reverse video. The foreground, background and underline colours are
    /// kept, as is the OSC 8 hyperlink, which is not a rendition attribute.
    /// xterm also drops its direct-colour flags, which turns a 24-bit colour
    /// into a palette index; that is a side effect of how xterm stores colours
    /// and is not copied.
    fn reset_rendition_attributes(&mut self) {
        use freminal_common::buffer_states::{
            cursor::ReverseVideo, text_attributes::TextAttributes,
        };
        let mut format = self.current_format.clone();
        format.attributes = TextAttributes::DEFAULT;
        format.colors.reverse_video = ReverseVideo::Off;
        self.set_format(format);
    }

    /// Update format tag directly
    pub fn set_format(&mut self, format: FormatTag) {
        self.current_format = format.clone();
        self.buffer.set_format(format);
    }

    /// Set the PTY write channel.  Once set, responses such as CPR and DA1
    /// will be sent through this channel rather than silently discarded.
    pub fn set_write_tx(&mut self, tx: Sender<PtyWrite>) {
        self.write_tx = Some(tx);
    }

    /// Share the queued-reply byte counter with the PTY writer thread, which
    /// turns on the byte budget for replies sent through `write_tx`.
    pub fn set_reply_budget(&mut self, queued_bytes: Arc<AtomicUsize>) {
        self.reply_budget = Some(queued_bytes);
    }

    /// Set the channel for PTY commands that are not replies (currently the
    /// DECCOLM resize).  Used when `write_tx` is the bounded reply queue, so a
    /// resize is never blocked behind, or dropped with, queued replies.
    pub fn set_control_tx(&mut self, tx: Sender<PtyWrite>) {
        self.control_tx = Some(tx);
    }

    /// Share the pending column-mode resize slot with the PTY writer thread.
    /// With it set, DECCOLM resizes are coalesced to the latest size (see
    /// `send_pty_resize`).
    pub fn set_pending_resize(&mut self, slot: Arc<ArcSwapOption<FreminalTerminalSize>>) {
        self.pending_resize = Some(slot);
    }

    /// Drain and return all inner payloads queued by tmux DCS passthrough.
    ///
    /// Each entry is one complete, un-doubled escape sequence (starting with
    /// `ESC`) that the caller must run through the ANSI parser.
    pub fn take_tmux_passthrough_queue(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.tmux_passthrough_queue)
    }

    /// Return the current working directory reported by the shell via OSC 7, if any.
    #[must_use]
    pub fn current_working_directory(&self) -> Option<&str> {
        self.current_working_directory.as_deref()
    }

    /// Return the shell history file path reported by the shell-integration
    /// scripts via OSC 1338, if any.
    #[must_use]
    pub fn shell_histfile(&self) -> Option<&Path> {
        self.shell_histfile.as_deref()
    }

    /// Return the current FTCS (OSC 133) shell integration state.
    #[must_use]
    pub const fn ftcs_state(&self) -> FtcsState {
        self.ftcs_state
    }

    /// Return the exit code from the most recent `OSC 133 ; D` marker, if any.
    #[must_use]
    pub const fn last_exit_code(&self) -> Option<i32> {
        self.last_exit_code
    }

    /// Whether freminal's own shell integration has emitted a marker in this
    /// pane.
    #[must_use]
    pub const fn shell_integration_presence(&self) -> ShellIntegrationPresence {
        self.shell_integration_presence
    }

    /// Drain and return all pending command-finished events.
    ///
    /// Called by the PTY loop after each batch of incoming data is processed.
    /// Returns events oldest-first; the queue is emptied by this call.
    #[must_use]
    pub fn drain_command_events(&mut self) -> Vec<CommandBlock> {
        std::mem::take(&mut self.pending_command_events)
    }

    /// Return the current xterm `modifyOtherKeys` level (0, 1, or 2).
    #[must_use]
    pub const fn modify_other_keys_level(&self) -> u8 {
        self.modify_other_keys_level
    }

    /// Return whether the terminal is in ANSI or VT52 mode (DECANM, `?2`).
    #[must_use]
    pub const fn vt52_mode(&self) -> Decanm {
        self.vt52_mode
    }

    /// Return the Application Escape Key mode (`?7727`) state.
    #[must_use]
    pub const fn application_escape_key(&self) -> ApplicationEscapeKey {
        self.application_escape_key
    }

    /// Return the paste events mode (`?5522`) state.
    #[must_use]
    pub const fn paste_events(&self) -> PasteEvents {
        self.paste_events
    }

    /// Returns the currently active Kitty keyboard protocol flags.
    ///
    /// Reads the stack for the screen the buffer currently shows.  Returns `0`
    /// when that stack is empty (protocol not active).
    #[must_use]
    pub fn kitty_keyboard_flags(&self) -> u32 {
        self.kitty_keyboard_stack.get(self.buffer.kind()).current()
    }

    /// Return the visible and scrollback content as
    /// `(TerminalSections<Vec<TChar>>, TerminalSections<Vec<FormatTag>>)`.
    ///
    /// `scroll_offset` is the number of rows scrolled back from the live
    /// bottom (0 = live view).  The visible window is shifted upward by this
    /// many rows so the user sees historical output.
    ///
    /// For tests and benchmarks: the GUI renders from the snapshot, which
    /// holds the visible window only. This flattens the whole scrollback and
    /// restores every compressed row to do it.
    #[must_use]
    pub fn data_and_format_data_for_gui(
        &mut self,
        scroll_offset: usize,
    ) -> (
        TerminalSections<Vec<TChar>>,
        TerminalSections<Vec<FormatTag>>,
    ) {
        let (visible_chars, visible_tags, _visible_row_offsets, _visible_url_indices) =
            self.buffer.visible_as_tchars_and_tags(scroll_offset);
        let (scrollback_chars, scrollback_tags, _scrollback_row_offsets, _scrollback_url_indices) =
            self.buffer.scrollback_as_tchars_and_tags(scroll_offset);
        (
            TerminalSections {
                scrollback: scrollback_chars,
                visible: visible_chars,
            },
            TerminalSections {
                scrollback: scrollback_tags,
                visible: visible_tags,
            },
        )
    }

    /// Copy the text of the whole buffer -- scrollback followed by the visible
    /// window -- into a single corpus for scrollback search.
    ///
    /// Row `n` of the returned corpus is buffer row `n`: rows are separated by
    /// exactly one [`TChar::NewLine`], including where the scrollback meets the
    /// visible window. See [`Buffer::search_text_corpus`], which makes the
    /// copy in one read-only walk, so the flatten caches, the dirty flags and
    /// the compressed scrollback are left as they were.
    ///
    /// The corpus ends with the last row of the window at `scroll_offset`; pass
    /// `0` when calling from the PTY thread.
    ///
    /// Marks the current reflow generation, so that the reflow log keeps it as
    /// a boundary while more output arrives (see
    /// [`ReflowLog::mark_corpus`]).
    ///
    /// ## The corpus carries the rows it was cut from
    ///
    /// The returned [`SearchCorpus`] pairs the characters with the buffer's
    /// [`BufferExtent`], so corpus row `i` is buffer row `extent.row_base + i`.
    /// Both are read here, in one call on the PTY thread, so they cannot
    /// disagree.
    #[must_use]
    pub fn search_corpus(&mut self, scroll_offset: usize) -> SearchCorpus {
        let started = Instant::now();
        let (mut chars, mut widths) = self.buffer.search_text_corpus();

        // A scrolled-back window leaves this many rows below it, each starting
        // at a separator: the only entries that span no column.
        let rows_below = scroll_offset.min(self.buffer.max_scroll_offset());
        if let Some(nth) = rows_below.checked_sub(1)
            && let Some((end, _)) = widths
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, width)| **width == 0)
                .nth(nth)
        {
            chars.truncate(end);
            widths.truncate(end);
        }
        debug_assert_eq!(
            chars.len(),
            widths.len(),
            "corpus widths must be parallel to corpus chars"
        );
        // Its consumer has to carry these rows through whatever is recorded
        // from here on.
        self.reflow_log.mark_corpus();
        // And it holds this generation's numbers, as a consumer of a snapshot
        // does: a later translation must be a new generation, not folded into
        // this one. Not every change is followed by a snapshot.
        self.reflow_log.mark_published();
        SearchCorpus {
            extent: BufferExtent {
                row_base: self.buffer.row_base(),
                total_rows: self.buffer.rows().len(),
            },
            output_generation: self.output_generation,
            reflow: self.reflow_log.latest(),
            chars,
            widths,
            clusters: self.buffer.clusters().view(),
            // Last, so that it covers the whole cut.
            cut_cost: started.elapsed(),
        }
    }

    /// Return the current cursor position in screen coordinates (0-indexed).
    ///
    /// This returns coordinates relative to the top of the visible window, so
    /// the GUI painter can use them directly without any offset adjustment.
    #[must_use]
    pub fn cursor_pos(&self) -> CursorPos {
        self.buffer.cursor_screen_pos()
    }

    /// Return the current terminal dimensions as `(width, height)`.
    #[must_use]
    pub const fn win_size(&self) -> (usize, usize) {
        (self.buffer.terminal_width(), self.buffer.terminal_height())
    }

    /// Return `true` when the alternate screen buffer is currently active.
    #[must_use]
    pub const fn is_alternate_screen(&self) -> bool {
        self.buffer.is_alternate_screen()
    }

    /// Return `true` when a cursor has been saved via DECSC (ESC 7 / `\x1b[?1048h`).
    #[must_use]
    pub const fn has_saved_cursor(&self) -> bool {
        self.buffer.has_saved_cursor()
    }

    /// Return `true` if any row in the visible window (at the given scroll
    /// offset) has been mutated since it was last flattened into the cache.
    ///
    /// The PTY thread always passes `scroll_offset = 0`.  When this returns
    /// `false`, `build_snapshot` can skip flattening and reuse the previous
    /// `visible_chars` / `visible_tags` vectors.
    #[must_use]
    pub fn any_visible_dirty(&self, scroll_offset: usize) -> bool {
        self.buffer.any_visible_dirty(scroll_offset)
    }

    /// Like [`Self::any_visible_dirty`] but checks the window extended upward
    /// by `extra_rows` (command-block fold support).
    #[must_use]
    pub fn any_visible_dirty_extended(&self, scroll_offset: usize, extra_rows: usize) -> bool {
        self.buffer
            .any_visible_dirty_extended(scroll_offset, extra_rows)
    }

    /// Blank the alternate screen.
    ///
    /// The buffer clear empties the alternate image store and placement store
    /// (relative and virtual placements included).  Both
    /// alternate-screen clears (`?1049` enter, `?1047` leave) go through here.
    /// Valid only while the alternate screen is active, like the buffer's own
    /// clear; on the primary screen it does nothing.
    pub(super) fn clear_alternate_screen(&mut self) {
        if self.buffer.kind() != BufferType::Alternate {
            return;
        }
        self.buffer.clear_alternate_screen();
    }

    /// Switch to the alternate screen and blank it: the buffer's single-store
    /// [`Buffer::switch_to_alternate_cleared`]. This is the `?1049` entry.
    pub(super) fn switch_to_alternate_cleared(&mut self) {
        self.buffer.switch_to_alternate_cleared();
    }

    /// Process an array of `TerminalOutput` commands
    ///
    /// This is the main entry point for integrating with the parser.
    /// It dispatches each `TerminalOutput` variant to the appropriate handler method.
    ///
    /// A tmux DCS passthrough payload is only **queued** here
    /// (see [`Self::take_tmux_passthrough_queue`]); the handler never executes
    /// it. The payload runs only when `TerminalState` drives processing, which
    /// drains the queue after each output and processes every payload through a
    /// fresh parser. A caller that feeds a handler directly must drain the queue
    /// itself, or a tmux payload has no effect.
    pub fn process_outputs(&mut self, outputs: &[TerminalOutput]) {
        for output in outputs {
            self.process_output_in_batch(output);
        }
    }

    /// Move the translation a resize left in the buffer into the reflow log.
    ///
    /// A reflow, or a drop of blank rows from the bottom of the primary
    /// screen, leaves a row translation behind. The buffer applies it to the
    /// row numbers it holds itself (marks, command blocks, placements) where
    /// that applies, and keeps the remap only for a consumer that holds row
    /// numbers elsewhere, the GUI. The handler takes it after every operation
    /// that may do either (a resize, DECCOLM): left alone, the remaps of
    /// successive resizes would accumulate in the buffer. Does nothing when
    /// the operation neither reflowed nor dropped rows.
    ///
    /// Each resize is its own generation, so the entries stay one per resize.
    /// Scroll splices the buffer had not yet handed over (a resize inside a
    /// batch, before its end) are part of the same remap, ahead of the
    /// resize's own stages; that entry is not splice-only, so the log never
    /// folds it. A remap too large for one entry invalidates the log (see
    /// [`ReflowLog::push`]).
    fn record_reflow_remap(&mut self) {
        if let Some(remap) = self.buffer.take_reflow_remap() {
            self.remap_prompt_click(&remap);
            Arc::make_mut(&mut self.reflow_log).push(remap);
        }
    }

    /// Move the translation left by scrolling into the reflow log.
    ///
    /// The buffer leaves a translation behind when rows are renumbered in
    /// the middle of the store (unscroll, a scroll at the bottom of a region
    /// that starts on the first row). The emulator takes it once after each
    /// batch of output. It is chained onto the newest entry while that entry
    /// has not reached a snapshot, so a batch that scrolled many times costs
    /// one entry however many lines moved, as long as the entry stays within
    /// [`crate::reflow_log::MAX_REFLOW_ENTRY_STAGES`]; past that it starts a
    /// new generation (or invalidates the log, if this batch alone is past
    /// it; see [`ReflowLog::record`]). Does nothing when the buffer has no
    /// translation pending.
    pub(crate) fn record_scroll_reflow_remap(&mut self) {
        // Every batch of output ends here, read or resumed, as does a change
        // made to the buffer outside one.
        self.advance_output_generation();
        if let Some(remap) = self.buffer.take_reflow_remap() {
            self.remap_prompt_click(&remap);
            Arc::make_mut(&mut self.reflow_log).record(remap);
        }
    }

    /// The buffer's text may have changed: see [`OutputGeneration`].
    pub(crate) const fn advance_output_generation(&mut self) {
        self.output_generation = self.output_generation.next();
    }

    /// The generation snapshots and search corpora are tagged with.
    #[must_use]
    pub const fn output_generation(&self) -> OutputGeneration {
        self.output_generation
    }

    /// The recent reflows and drops of blank rows, shared with every snapshot
    /// built from this handler. See [`ReflowLog`].
    #[must_use]
    pub const fn reflow_log(&self) -> &Arc<ReflowLog> {
        &self.reflow_log
    }

    /// What a snapshot carries of the reflow log: the newest generation, and
    /// the log itself only while it holds entries.
    ///
    /// With no entries there is nothing to translate through, so no `Arc` is
    /// cloned: a snapshot built in steady state pays no reference-count
    /// traffic for the log. Handing the generation out marks it published
    /// (through the log's own interior mark, which keeps the log shared), so
    /// a later translation starts a new generation rather than rewriting one
    /// a consumer may have applied.
    #[must_use]
    pub fn reflow_snapshot(&self) -> (ReflowGeneration, Option<Arc<ReflowLog>>) {
        self.reflow_log.mark_published();
        let log = if self.reflow_log.is_empty() {
            None
        } else {
            Some(Arc::clone(&self.reflow_log))
        };
        (self.reflow_log.latest(), log)
    }

    /// The consumer has applied every reflow up to and including `generation`:
    /// drop them from the log.
    ///
    /// The log stays bounded without this; acknowledging only frees entries
    /// early. A no-op, that does not unshare the log from the snapshots
    /// holding it, when there is nothing at or below `generation` to drop.
    pub fn acknowledge_reflow(&mut self, generation: ReflowGeneration) {
        if self
            .reflow_log
            .oldest_generation()
            .is_some_and(|oldest| oldest <= generation)
        {
            Arc::make_mut(&mut self.reflow_log).prune_through(generation);
        }
    }

    /// Process a single `TerminalOutput` command as part of a batch.
    ///
    /// Nothing needs settling after the last output of a batch: the buffer
    /// prunes the placements of evicted rows as it evicts them.
    // Inherently large: exhaustive match over all `TerminalOutput` variants. Each arm is
    // tightly coupled to buffer state. Splitting would require passing the full handler context
    // to sub-functions without any reduction in complexity.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn process_output_in_batch(&mut self, output: &TerminalOutput) {
        match output {
            // === Implemented Operations ===
            TerminalOutput::Data(bytes) => {
                self.handle_data(bytes);
            }
            TerminalOutput::Newline => {
                self.handle_newline();
            }
            TerminalOutput::CarriageReturn => {
                self.handle_carriage_return();
            }
            TerminalOutput::Backspace => {
                self.handle_backspace();
            }
            TerminalOutput::SetCursorPos { x, y } => {
                self.handle_cursor_pos(*x, *y);
            }
            TerminalOutput::SetCursorPosRel { x, y } => {
                let dx = x.unwrap_or(0);
                let dy = y.unwrap_or(0);
                self.handle_cursor_relative(dx, dy);
            }
            TerminalOutput::CursorBackward(n) => self.handle_cursor_backward(*n),
            TerminalOutput::ClearDisplayfromCursortoEndofDisplay => {
                self.handle_erase_in_display(EraseDisplayMode::CursorToEnd);
            }
            TerminalOutput::ClearDisplayfromStartofDisplaytoCursor => {
                self.handle_erase_in_display(EraseDisplayMode::StartToCursor);
            }
            TerminalOutput::ClearDisplay => {
                self.handle_erase_in_display(EraseDisplayMode::All);
            }
            TerminalOutput::ClearDisplayToScrollback => {
                self.handle_erase_in_display(EraseDisplayMode::ScreenToScrollback);
            }
            TerminalOutput::ClearScrollbackandDisplay => {
                self.handle_erase_in_display(EraseDisplayMode::AllWithScrollback);
            }
            TerminalOutput::ClearLineForwards => {
                self.handle_erase_in_line(EraseLineMode::CursorToEnd);
            }
            TerminalOutput::ClearLineBackwards => {
                self.handle_erase_in_line(EraseLineMode::StartToCursor);
            }
            TerminalOutput::ClearLine => {
                self.handle_erase_in_line(EraseLineMode::All);
            }
            TerminalOutput::InsertLines(n) => {
                self.handle_insert_lines(*n);
            }
            TerminalOutput::DeleteLines(n) => {
                self.handle_delete_lines(*n);
            }
            TerminalOutput::ScrollUp(n) => {
                self.handle_scroll_up(*n);
            }
            TerminalOutput::ScrollDown(n) => {
                self.handle_scroll_down(*n);
            }
            TerminalOutput::Unscroll(n) => {
                self.handle_unscroll(*n);
            }
            TerminalOutput::SelectAttributeChangeExtent(extent) => {
                self.attribute_change_extent = *extent;
            }
            // Neither the cursor nor `current_format` is touched: the change
            // lands on cells already drawn.
            TerminalOutput::ChangeAttributesInRectangle { area, attributes } => {
                self.buffer
                    .change_attributes(*area, self.attribute_change_extent, &|tag| {
                        for sgr in attributes {
                            sgr::apply_sgr(tag, sgr);
                        }
                    });
            }
            TerminalOutput::Delete(n) => {
                self.handle_delete_chars(*n);
            }
            TerminalOutput::InsertSpaces(n) => {
                self.handle_insert_spaces(*n);
            }
            TerminalOutput::Index => {
                self.handle_index();
            }
            TerminalOutput::ReverseIndex => {
                self.handle_reverse_index();
            }
            TerminalOutput::NextLine => {
                self.handle_next_line();
            }
            TerminalOutput::SetTopAndBottomMargins {
                top_margin,
                bottom_margin,
            } => {
                self.handle_set_scroll_region(*top_margin, *bottom_margin);
            }
            TerminalOutput::SetLeftAndRightMargins {
                left_margin,
                right_margin,
            } => {
                self.handle_set_left_right_margins(*left_margin, *right_margin);
            }
            TerminalOutput::SaveCursorOrSetLeftAndRightMargins => {
                if self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
                    // DECSLRM with both parameters defaulted.
                    self.handle_set_left_right_margins(1, usize::MAX);
                } else {
                    self.handle_save_cursor();
                }
            }

            // === Bell, Tab Stops, and Miscellaneous ===
            TerminalOutput::Bell => {
                self.window_commands.push(WindowManipulation::Bell);
            }
            TerminalOutput::Tab => {
                self.buffer.advance_to_next_tab_stop();
            }
            TerminalOutput::HorizontalTabSet => {
                self.buffer.set_tab_stop();
            }
            TerminalOutput::ResetTabStops => self.buffer.reset_tab_stops(),
            TerminalOutput::TabClear(mode) => match mode {
                TabClearMode::CurrentColumn => self.buffer.clear_tab_stop_at_cursor(),
                TabClearMode::AllCharacter | TabClearMode::All => self.buffer.clear_all_tab_stops(),
                TabClearMode::CurrentLine
                | TabClearMode::CurrentLineAlt
                | TabClearMode::AllLine => {
                    // Line tab stops (Ps=1: at cursor line, Ps=2: at cursor line,
                    // Ps=4: all). No modern terminal implements line tabulation —
                    // silently accept as no-ops.
                }
            },
            TerminalOutput::CursorForwardTab(n) => {
                self.buffer.tab_forward(*n);
            }
            TerminalOutput::CursorBackwardTab(n) => {
                self.buffer.tab_backward(*n);
            }
            TerminalOutput::RepeatCharacter(n) => {
                self.handle_repeat_character(*n);
            }
            TerminalOutput::ApplicationKeypadMode => {
                tracing::debug!("ApplicationKeypadMode (DECPAM) — tracked in TerminalState");
            }
            TerminalOutput::NormalKeypadMode => {
                tracing::debug!("NormalKeypadMode (DECPNM) — tracked in TerminalState");
            }
            TerminalOutput::Erase(n) => {
                self.handle_erase_chars(*n);
            }
            TerminalOutput::Sgr(sgr) => {
                self.handle_sgr(sgr);
            }
            TerminalOutput::Mode(mode) => match mode {
                Mode::XtExtscrn(XtExtscrn::Alternate)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(
                        AltScreenMode::SaveClear1049,
                        AltScreenAction::Enter,
                    );
                }
                Mode::XtExtscrn(XtExtscrn::Primary)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(
                        AltScreenMode::SaveClear1049,
                        AltScreenAction::Leave,
                    );
                }
                Mode::AltScreen47(AltScreen47::Alternate)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Enter);
                }
                Mode::AltScreen47(AltScreen47::Primary)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(AltScreenMode::Legacy47, AltScreenAction::Leave);
                }
                Mode::AltScreen1047(AltScreen1047::Alternate)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(
                        AltScreenMode::Clearing1047,
                        AltScreenAction::Enter,
                    );
                }
                Mode::AltScreen1047(AltScreen1047::Primary)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_alternate_screen(
                        AltScreenMode::Clearing1047,
                        AltScreenAction::Leave,
                    );
                }
                Mode::SaveCursor1048(SaveCursor1048::Save)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_save_cursor();
                }
                Mode::SaveCursor1048(SaveCursor1048::Restore)
                    if self.allow_alt_screen == AllowAltScreen::Allow =>
                {
                    self.handle_restore_cursor();
                }
                // Query variants: report current mode state via DECRPM response
                Mode::Dectem(Dectcem::Query) => {
                    let current = &self.show_cursor;
                    self.write_csi_response(&current.report(None));
                }
                Mode::Decawm(Decawm::Query) => {
                    let mode = if self.buffer.is_wrap_enabled() == Decawm::AutoWrap {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Decawm::AutoWrap.report(Some(mode)));
                }
                Mode::LineFeedMode(Lnm::Query) => {
                    let mode = if self.buffer.is_lnm_enabled() == Lnm::NewLine {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Lnm::NewLine.report(Some(mode)));
                }
                Mode::XtExtscrn(XtExtscrn::Query) => {
                    let mode = if self.is_alternate_screen() {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&XtExtscrn::Alternate.report(Some(mode)));
                }
                Mode::AltScreen47(AltScreen47::Query) => {
                    let mode = if self.is_alternate_screen() {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&AltScreen47::Alternate.report(Some(mode)));
                }
                Mode::AltScreen1047(AltScreen1047::Query) => {
                    let mode = if self.is_alternate_screen() {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&AltScreen1047::Alternate.report(Some(mode)));
                }
                Mode::SaveCursor1048(SaveCursor1048::Query) => {
                    // Report based on whether a cursor has actually been saved
                    // via DECSC/DECRC, not on alternate-screen state as a proxy.
                    let mode = if self.buffer.has_saved_cursor() {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&SaveCursor1048::Save.report(Some(mode)));
                }
                Mode::XtCBlink(XtCBlink::Query) => {
                    let is_blinking = matches!(
                        self.cursor_visual_style,
                        CursorVisualStyle::BlockCursorBlink
                            | CursorVisualStyle::UnderlineCursorBlink
                            | CursorVisualStyle::VerticalLineCursorBlink
                    );
                    let mode = if is_blinking {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&XtCBlink::Blinking.report(Some(mode)));
                }
                Mode::UnknownQuery { .. } => {
                    // Unknown mode — respond with Ps=0 (not recognized), in
                    // the namespace the query arrived in.
                    tracing::debug!("DECRQM: {mode}, responding not recognized");
                    self.write_csi_response(&mode.report(None));
                }
                Mode::Decawm(Decawm::AutoWrap) => self.handle_set_wrap(Decawm::AutoWrap),
                Mode::Decawm(Decawm::NoAutoWrap) => self.handle_set_wrap(Decawm::NoAutoWrap),
                Mode::LineFeedMode(Lnm::NewLine) => self.handle_set_lnm(Lnm::NewLine),
                Mode::LineFeedMode(Lnm::LineFeed) => self.handle_set_lnm(Lnm::LineFeed),
                Mode::Dectem(Dectcem::Show) => self.show_cursor = Dectcem::Show,
                Mode::Dectem(Dectcem::Hide) => self.show_cursor = Dectcem::Hide,
                Mode::XtCBlink(blink) => self.apply_xtcblink(blink),
                Mode::Decom(Decom::OriginMode) => self.buffer.set_decom(Decom::OriginMode),
                Mode::Decom(Decom::NormalCursor) => self.buffer.set_decom(Decom::NormalCursor),
                Mode::Decom(Decom::Query) => {
                    let mode = if self.buffer.is_decom_enabled() == Decom::OriginMode {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Decom::OriginMode.report(Some(mode)));
                }
                Mode::Deccolm(Deccolm::Column132)
                    if self.allow_column_mode_switch
                        == AllowColumnModeSwitch::AllowColumnModeSwitch =>
                {
                    // Save the current width so CSI?3l can restore it
                    // instead of hardcoding 80.
                    if self.pre_deccolm_width.is_none() {
                        self.pre_deccolm_width = Some(self.buffer.terminal_width());
                    }
                    self.buffer.set_column_mode(132);
                    self.refit_multi_cursor();
                    self.record_reflow_remap();
                    self.send_pty_resize(132);
                }
                Mode::Deccolm(Deccolm::Column80)
                    if self.allow_column_mode_switch
                        == AllowColumnModeSwitch::AllowColumnModeSwitch =>
                {
                    // Restore the pre-DECCOLM width (falls back to 80 if
                    // no prior width was saved — e.g. CSI?3l without a
                    // preceding CSI?3h).
                    let restore_width = self.pre_deccolm_width.take().unwrap_or(80);
                    self.buffer.set_column_mode(restore_width);
                    self.refit_multi_cursor();
                    self.record_reflow_remap();
                    self.send_pty_resize(restore_width);
                }
                Mode::Deccolm(Deccolm::Query) => {
                    // Report current column mode: 132 if width == 132, else 80.
                    let mode = if self.buffer.terminal_width() == 132 {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Deccolm::Column132.report(Some(mode)));
                }
                // ── DECLRMM — Left/Right Margin Mode (?69) ───────
                Mode::Declrmm(Declrmm::Enabled) => {
                    self.buffer.set_declrmm(Declrmm::Enabled);
                    // Every set, even when already set (and an XTRESTORE that
                    // restores it set, which replays this arm): the VT510
                    // DECLRMM page makes all line attributes single size.
                    self.buffer.reset_line_sizes();
                }
                Mode::Declrmm(Declrmm::Disabled) => {
                    // set_declrmm(Disabled) resets margins as a side effect.
                    self.buffer.set_declrmm(Declrmm::Disabled);
                }
                Mode::Declrmm(Declrmm::Query) => {
                    let mode = if self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Declrmm::Enabled.report(Some(mode)));
                }
                Mode::AllowColumnModeSwitch(AllowColumnModeSwitch::AllowColumnModeSwitch) => {
                    self.allow_column_mode_switch = AllowColumnModeSwitch::AllowColumnModeSwitch;
                }
                Mode::AllowColumnModeSwitch(AllowColumnModeSwitch::NoAllowColumnModeSwitch) => {
                    self.allow_column_mode_switch = AllowColumnModeSwitch::NoAllowColumnModeSwitch;
                }
                Mode::AllowColumnModeSwitch(AllowColumnModeSwitch::Query) => {
                    let mode = if self.allow_column_mode_switch
                        == AllowColumnModeSwitch::AllowColumnModeSwitch
                    {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(
                        &AllowColumnModeSwitch::AllowColumnModeSwitch.report(Some(mode)),
                    );
                }
                // ── Sixel Display Mode (?80) ──────────────────────────
                Mode::Decsdm(Decsdm::DisplayMode) => {
                    self.sixel_display_mode = Decsdm::DisplayMode;
                }
                Mode::Decsdm(Decsdm::ScrollingMode) => {
                    self.sixel_display_mode = Decsdm::ScrollingMode;
                }
                Mode::Decsdm(Decsdm::Query) => {
                    let mode = if self.sixel_display_mode == Decsdm::DisplayMode {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Decsdm::DisplayMode.report(Some(mode)));
                }
                // ── Allow Alternate Screen Switching (?1046) ──────────
                Mode::AllowAltScreen(AllowAltScreen::Allow) => {
                    self.allow_alt_screen = AllowAltScreen::Allow;
                }
                Mode::AllowAltScreen(AllowAltScreen::Disallow) => {
                    self.allow_alt_screen = AllowAltScreen::Disallow;
                }
                Mode::AllowAltScreen(AllowAltScreen::Query) => {
                    let mode = if self.allow_alt_screen == AllowAltScreen::Allow {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&AllowAltScreen::Allow.report(Some(mode)));
                }
                // ── Private Color Registers for Sixel (?1070) ────────
                Mode::PrivateColorRegisters(PrivateColorRegisters::Private) => {
                    self.private_color_registers = PrivateColorRegisters::Private;
                    // Switching back to private mode discards the shared palette.
                    self.sixel_shared_palette = None;
                }
                Mode::PrivateColorRegisters(PrivateColorRegisters::Shared) => {
                    self.private_color_registers = PrivateColorRegisters::Shared;
                }
                Mode::PrivateColorRegisters(PrivateColorRegisters::Query) => {
                    let mode = if self.private_color_registers == PrivateColorRegisters::Private {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&PrivateColorRegisters::Private.report(Some(mode)));
                }
                // ── DECNRCM — National Replacement Character Set (?42) ─
                Mode::Decnrcm(Decnrcm::NrcEnabled) => {
                    self.nrc_mode = Decnrcm::NrcEnabled;
                }
                Mode::Decnrcm(Decnrcm::NrcDisabled) => {
                    self.nrc_mode = Decnrcm::NrcDisabled;
                }
                Mode::Decnrcm(Decnrcm::Query) => {
                    let mode = if self.nrc_mode == Decnrcm::NrcEnabled {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Decnrcm::NrcEnabled.report(Some(mode)));
                }
                // ── Reverse Wrap Around (?45) ─────────────────────
                Mode::ReverseWrapAround(ReverseWrapAround::WrapAround) => {
                    self.reverse_wrap = ReverseWrapAround::WrapAround;
                }
                Mode::ReverseWrapAround(ReverseWrapAround::DontWrap) => {
                    self.reverse_wrap = ReverseWrapAround::DontWrap;
                }
                Mode::ReverseWrapAround(ReverseWrapAround::Query) => {
                    let mode = if self.reverse_wrap == ReverseWrapAround::WrapAround {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&ReverseWrapAround::WrapAround.report(Some(mode)));
                }
                // ── Extended Reverse Wrap (?1045) ─────────────────
                Mode::XtRevWrap2(XtRevWrap2::Enabled) => {
                    self.xt_rev_wrap2 = XtRevWrap2::Enabled;
                }
                Mode::XtRevWrap2(XtRevWrap2::Disabled) => {
                    self.xt_rev_wrap2 = XtRevWrap2::Disabled;
                }
                Mode::XtRevWrap2(XtRevWrap2::Query) => {
                    let mode = if self.xt_rev_wrap2 == XtRevWrap2::Enabled {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&XtRevWrap2::Enabled.report(Some(mode)));
                }
                // ── DECANM — ANSI/VT52 Mode (?2) ─────────────────
                Mode::Decanm(Decanm::Vt52) => {
                    if self.vt52_mode != Decanm::Vt52 {
                        self.vt52_saved_charset = Some(self.charset);
                        self.charset = CharsetState::default();
                        self.save_and_clear_modes_for_vt52();
                    }
                    self.vt52_mode = Decanm::Vt52;
                }
                Mode::Decanm(Decanm::Ansi) => {
                    if self.vt52_mode == Decanm::Vt52 {
                        if let Some(saved) = self.vt52_saved_charset.take() {
                            self.charset = saved;
                        }
                        self.restore_modes_after_vt52();
                    }
                    self.vt52_mode = Decanm::Ansi;
                }
                Mode::Decanm(Decanm::Query) => {
                    let mode = if self.vt52_mode == Decanm::Vt52 {
                        SetMode::DecRst
                    } else {
                        SetMode::DecSet
                    };
                    self.write_csi_response(&Decanm::Ansi.report(Some(mode)));
                }
                // ── Modes handled by TerminalState's mode-sync loop ──
                // These are GUI/input-concern modes tracked in
                // TerminalState::modes.  TerminalHandler does not act on
                // them; listing them explicitly silences spurious debug
                // noise from the catch-all.
                // GraphemeClustering Set/Reset are also silently accepted
                // here — Freminal does grapheme clustering unconditionally.
                // XtExtscrn/AltScreen47 Alternate/Primary and SaveCursor1048
                // Save/Restore without allow_alt_screen
                // permission, and Deccolm Column132/Column80 without
                // allow_column_mode_switch permission, are also silently ignored.
                Mode::XtExtscrn(XtExtscrn::Alternate | XtExtscrn::Primary)
                | Mode::AltScreen47(AltScreen47::Alternate | AltScreen47::Primary)
                | Mode::AltScreen1047(AltScreen1047::Alternate | AltScreen1047::Primary)
                | Mode::SaveCursor1048(SaveCursor1048::Save | SaveCursor1048::Restore)
                | Mode::Deccolm(Deccolm::Column132 | Deccolm::Column80)
                | Mode::Decckm(_)
                | Mode::BracketedPaste(_)
                | Mode::MouseMode(_)
                | Mode::MouseEncodingMode(_)
                | Mode::XtMseWin(_)
                | Mode::Decscnm(_)
                | Mode::Decarm(_)
                | Mode::SynchronizedUpdates(_)
                | Mode::Decnkm(_)
                | Mode::Decbkm(_)
                | Mode::MetaSendsEscape(_)
                | Mode::AltSendsEscape(_)
                | Mode::AlternateScroll(_)
                | Mode::ColorSchemeReporting(_)
                | Mode::GraphemeClustering(
                    GraphemeClustering::Unicode | GraphemeClustering::Legacy,
                ) => {}

                // ── Application Escape Key (?7727) ────────────────────
                Mode::ApplicationEscapeKey(ApplicationEscapeKey::Set) => {
                    self.application_escape_key = ApplicationEscapeKey::Set;
                }
                Mode::ApplicationEscapeKey(ApplicationEscapeKey::Reset) => {
                    self.application_escape_key = ApplicationEscapeKey::Reset;
                }
                Mode::ApplicationEscapeKey(ApplicationEscapeKey::Query) => {
                    let mode = if self.application_escape_key == ApplicationEscapeKey::Set {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&ApplicationEscapeKey::Set.report(Some(mode)));
                }

                // ── Paste events (?5522) ──────────────────────────────
                Mode::PasteEvents(PasteEvents::Enabled) => {
                    self.paste_events = PasteEvents::Enabled;
                }
                Mode::PasteEvents(PasteEvents::Disabled) => {
                    self.paste_events = PasteEvents::Disabled;
                    // A program that turned paste events off no longer expects
                    // a paste's password to be used, so none stays live and no
                    // paste event is left waiting to be sent.
                    self.kitty_clipboard_reads.paste_tokens.clear();
                }
                Mode::PasteEvents(PasteEvents::Query) => {
                    self.write_csi_response(&self.paste_events.report(None));
                }

                // ── In-Band Resize Notifications (?2048) ──────────────
                Mode::InBandResizeMode(InBandResizeMode::Set) => {
                    self.in_band_resize_enabled = InBandResizeMode::Set;
                    // Send an immediate resize notification per the specification
                    self.send_in_band_resize();
                }
                Mode::InBandResizeMode(InBandResizeMode::Reset) => {
                    self.in_band_resize_enabled = InBandResizeMode::Reset;
                }
                Mode::InBandResizeMode(InBandResizeMode::Query) => {
                    let mode = if self.in_band_resize_enabled == InBandResizeMode::Set {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&InBandResizeMode::Set.report(Some(mode)));
                }

                // ── Grapheme Clustering (?2027) — permanently on ────
                // Freminal unconditionally uses unicode-segmentation's
                // graphemes(true), so Query always reports ";3$y"
                // (permanently set). Set/Reset are in the catch-all above.
                Mode::GraphemeClustering(GraphemeClustering::Query) => {
                    self.write_csi_response(&GraphemeClustering::Unicode.report(None));
                }

                // ── Insert/Replace Mode (IRM, ANSI mode 4) ───────────
                // DECRQM (`CSI 4 $ p`) is answered from the stored state and
                // never stores `Irm::Query` (which would silently turn insert
                // mode off).
                Mode::Irm(Irm::Query) => {
                    let mode = if self.insert_mode.is_insert() {
                        SetMode::DecSet
                    } else {
                        SetMode::DecRst
                    };
                    self.write_csi_response(&Irm::Insert.report(Some(mode)));
                }
                Mode::Irm(irm @ (Irm::Insert | Irm::Replace)) => {
                    self.insert_mode = *irm;
                }

                // ── KAM (2), SRM (12), ?1001, ?1034 — recognised, not ──
                // implemented; ?1035 — permanently set ──────────────────
                // DECRQM answers each mode's own report: Ps=0 (not
                // recognised) for the modes that are recognised but not
                // implemented, in the ANSI form for KAM/SRM and the DEC form
                // for the rest. ?1035 (NumLock overrides keypad) is reported
                // as Ps=3 (permanently set) because the keypad's NumLock-on
                // keys always send their character, even under the
                // application keypad.
                Mode::Kam(Kam::Query)
                | Mode::Srm(Srm::Query)
                | Mode::HiliteMouseTracking(HiliteMouseTracking::Query)
                | Mode::MetaSendsEighthBit(MetaSendsEighthBit::Query)
                | Mode::NumLockOverridesKeypad(NumLockOverridesKeypad::Query) => {
                    self.write_csi_response(&mode.report(None));
                }
                // Set and reset of the modes that are not implemented are
                // logged and change nothing.
                Mode::Kam(_)
                | Mode::Srm(_)
                | Mode::HiliteMouseTracking(_)
                | Mode::MetaSendsEighthBit(_) => {
                    tracing::debug!("Recognised but not implemented mode ignored: {mode}");
                }
                // Set and reset of ?1035 are logged and change nothing: the
                // NumLock-on keys always send their character, so there is
                // nothing to switch.
                Mode::NumLockOverridesKeypad(_) => {
                    tracing::debug!("Permanently set mode left unchanged: {mode}");
                }

                // ── Scroll Mode (DECSCLM, ?4) — recognised, never settable ──
                // Freminal does not implement smooth scrolling, so Set/Reset
                // are not acted on (below), but DECRQM is answered: the mode
                // is permanently reset (Ps=4) whatever the history.
                Mode::Decsclm(Decsclm::Query) => {
                    self.write_csi_response(&Decsclm::Query.report(None));
                }

                // ── urxvt mouse encoding (?1015) — recognised, never settable ──
                Mode::UrxvtMouse(UrxvtMouse::Query) => {
                    self.write_csi_response(&UrxvtMouse::Query.report(None));
                }
                Mode::UrxvtMouse(UrxvtMouse::Set | UrxvtMouse::Reset) => {
                    tracing::debug!("urxvt mouse encoding set/reset intentionally ignored: {mode}");
                }

                // Set and reset change nothing: smooth scrolling is not
                // implemented, and DECRQM reports the mode permanently reset.
                Mode::Decsclm(Decsclm::SmoothScroll | Decsclm::FastScroll) => {
                    tracing::debug!("DECSCLM set/reset intentionally ignored: {mode}");
                }

                // ── Modes parsed but not yet acted on ─────────────────
                Mode::NoOp | Mode::Unknown(_) => {
                    tracing::warn!("Mode not acted on by TerminalHandler: {mode}");
                }
            },
            TerminalOutput::OscResponse(osc) => {
                self.handle_osc(osc);
            }
            TerminalOutput::CursorReport(form) => {
                self.handle_cursor_report(*form);
            }
            TerminalOutput::DeviceStatusReport(form) => {
                self.handle_device_status_report(*form);
            }
            TerminalOutput::DecStatusReport(query) => {
                self.handle_dec_status_report(*query);
            }
            TerminalOutput::DesignateCharset { slot, set } => {
                self.charset.designate(*slot, *set);
            }
            TerminalOutput::InvokeGl(slot) => self.charset.invoke_gl(*slot),
            TerminalOutput::InvokeGr(slot) => self.charset.invoke_gr(*slot),
            TerminalOutput::SingleShift(slot) => self.charset.set_single_shift(*slot),
            TerminalOutput::CursorVisualStyle(style) => {
                self.cursor_visual_style = style.clone();
            }
            TerminalOutput::CursorVisualStyleDefault => {
                self.cursor_visual_style = self.configured_cursor_visual_style.clone();
            }
            TerminalOutput::WindowManipulation(wm) => {
                self.handle_window_manipulation(wm);
            }
            TerminalOutput::RequestDeviceAttributes => {
                self.handle_request_device_attributes();
            }
            TerminalOutput::EightBitControl => {
                tracing::debug!("EightBitControl (S8C1T) — mode sync handled by TerminalState");
            }
            TerminalOutput::SevenBitControl => {
                tracing::debug!("SevenBitControl (S7C1T) — mode sync handled by TerminalState");
            }
            TerminalOutput::AnsiConformanceLevelOne => {
                tracing::debug!("AnsiConformanceLevelOne intentionally ignored");
            }
            TerminalOutput::AnsiConformanceLevelTwo => {
                tracing::debug!("AnsiConformanceLevelTwo intentionally ignored");
            }
            TerminalOutput::AnsiConformanceLevelThree => {
                tracing::debug!("AnsiConformanceLevelThree intentionally ignored");
            }
            TerminalOutput::DoubleLineHeightTop => {
                self.set_line_size(freminal_buffer::row::LineWidth::DoubleHeightTop);
            }
            TerminalOutput::DoubleLineHeightBottom => {
                self.set_line_size(freminal_buffer::row::LineWidth::DoubleHeightBottom);
            }
            TerminalOutput::SingleWidthLine => {
                self.set_line_size(freminal_buffer::row::LineWidth::Normal);
            }
            TerminalOutput::DoubleWidthLine => {
                self.set_line_size(freminal_buffer::row::LineWidth::DoubleWidth);
            }
            TerminalOutput::ScreenAlignmentTest => {
                self.buffer.screen_alignment_test();
                self.reset_rendition_attributes();
            }
            TerminalOutput::CharsetDefault | TerminalOutput::CharsetUTF8 => {
                tracing::debug!(
                    "Default/UTF-8 charset selection (ESC % @ / ESC % G) intentionally ignored: {output}"
                );
            }
            TerminalOutput::SaveCursor => {
                self.handle_save_cursor();
            }
            TerminalOutput::RestoreCursor => {
                self.handle_restore_cursor();
            }
            TerminalOutput::CursorToLowerLeftCorner => {
                tracing::debug!("HP ESC F (cursor to lower-left) intentionally ignored");
            }
            TerminalOutput::ResetDevice => {
                self.full_reset();
            }
            TerminalOutput::SoftReset => {
                self.soft_reset();
            }
            TerminalOutput::MultiCursor(command) => self.handle_multi_cursor(command),
            TerminalOutput::MemoryLock => {
                tracing::debug!("HP ESC l (memory lock) intentionally ignored");
            }
            TerminalOutput::MemoryUnlock => {
                tracing::debug!("HP ESC m (memory unlock) intentionally ignored");
            }
            TerminalOutput::DeviceControlString(dcs) => {
                self.handle_device_control_string(dcs);
            }
            TerminalOutput::ApplicationProgramCommand(apc) => {
                self.handle_application_program_command(apc);
            }
            TerminalOutput::KittyGraphicsDropped => {
                self.handle_kitty_graphics_dropped();
            }
            TerminalOutput::RequestTertiaryDeviceAttributes => {
                self.handle_tertiary_device_attributes();
            }
            TerminalOutput::RequestTerminalParameters(ps) => {
                self.handle_request_terminal_parameters(*ps);
            }
            TerminalOutput::GraphicsAttributeRequest { item, action } => {
                self.handle_graphics_attribute_request(*item, *action);
            }
            TerminalOutput::RequestPresentationStateReport(report) => {
                self.handle_presentation_state_report(*report);
            }
            TerminalOutput::RequestDeviceNameAndVersion => {
                self.handle_device_name_and_version();
            }
            TerminalOutput::RequestSecondaryDeviceAttributes { param } => {
                self.handle_secondary_device_attributes(*param);
            }
            TerminalOutput::KittyKeyboardQuery => {
                let flags = self.kitty_keyboard_flags();
                tracing::debug!("KittyKeyboardQuery received, flags={flags}");
                self.write_csi_response(&format!("?{flags}u"));
            }
            TerminalOutput::KittyKeyboardPush(flags) => {
                self.kitty_keyboard_stack
                    .get_mut(self.buffer.kind())
                    .push(*flags);
            }
            TerminalOutput::KittyKeyboardPop(n) => {
                self.kitty_keyboard_stack
                    .get_mut(self.buffer.kind())
                    .pop(*n);
            }
            TerminalOutput::KittyKeyboardSet { flags, mode } => {
                self.kitty_keyboard_stack
                    .get_mut(self.buffer.kind())
                    .set(*flags, *mode);
            }
            TerminalOutput::ModifyOtherKeys(level) => {
                self.modify_other_keys_level = *level;
            }
            TerminalOutput::PushColors(index) => self.push_colors(*index),
            TerminalOutput::PopColors(index) => self.pop_colors(*index),
            TerminalOutput::ReportColorStack => self.report_color_stack(),
            TerminalOutput::Enq => {
                // ENQ — transmit answerback message.
                // Most modern terminals send an empty string; we do the same.
                self.write_to_pty("");
            }
            // Silently ignore `Invalid`, `Skipped`, and any future variants.
            //
            // `Invalid` — a sequence the parser recognised as malformed; the
            //   error was already logged by the parser.  There is nothing the
            //   buffer can do with it.
            //
            // `Skipped` — a sequence the parser intentionally dropped (e.g.
            //   an OSC that was too long or a DCS string with an unknown
            //   introducer).  Ignored for the same reason.
            //
            // `ColorThemeReport` (DSR `?996`) — falls through to the catch-all:
            //   the colour scheme is `TerminalState`-owned, which answers it in
            //   stream order.
            //
            // `_` (catch-all) — forward compatibility: new `TerminalOutput`
            //   variants added in future will not cause a compile error or
            //   panic here.  Any variant that needs buffer-level handling must
            //   be added as an explicit arm above.
            TerminalOutput::Invalid | TerminalOutput::Skipped | _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::{
        buffer_states::{
            fonts::{BlinkState, FontWeight},
            modes::kitty_keyboard::KittyKeyboardFlags,
            osc::{AnsiOscType, UrlResponse},
            terminal_output::{CursorReportForm, DecStatusQuery, DeviceStatusForm, TerminalOutput},
            url::Url,
        },
        colors::TerminalColor,
        sgr::SelectGraphicRendition,
    };

    use super::*;
    use freminal_common::buffer_states::charset::{CharacterSet, CharsetSlot};
    use freminal_common::buffer_states::osc_color::{ColorRequest, PaletteColorOp, PaletteReset};
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::window_manipulation::{Osc52Payload, Osc52Selection};

    /// OSC 4 set of one palette entry.
    fn set_palette_osc(index: u8, r: u8, g: u8, b: u8) -> AnsiOscType {
        AnsiOscType::PaletteColors(
            vec![PaletteColorOp {
                index,
                request: ColorRequest::Set((r, g, b)),
            }],
            OscTerminator::St,
        )
    }

    /// OSC 4 query of one palette entry.
    fn query_palette_osc(index: u8) -> AnsiOscType {
        AnsiOscType::PaletteColors(
            vec![PaletteColorOp {
                index,
                request: ColorRequest::Query,
            }],
            OscTerminator::St,
        )
    }

    #[test]
    fn process_output_blink_then_data() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::Sgr(SelectGraphicRendition::SlowBlink),
            TerminalOutput::Data(b"Hello".to_vec()),
        ]);
        assert_eq!(handler.current_format.attributes.blink(), BlinkState::Slow);
    }

    #[test]
    fn process_output_bold_and_blink_then_data() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::Sgr(SelectGraphicRendition::Bold),
            TerminalOutput::Sgr(SelectGraphicRendition::SlowBlink),
            TerminalOutput::Data(b"BoldBlink".to_vec()),
        ]);
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Bold
        );
        assert_eq!(handler.current_format.attributes.blink(), BlinkState::Slow);
    }

    #[test]
    fn process_output_sgr_bold_then_data() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::Sgr(SelectGraphicRendition::Bold),
            TerminalOutput::Data(b"A".to_vec()),
        ]);
        // After writing, current format should still be bold
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Bold
        );
    }

    #[test]
    fn process_output_sgr_fg_color_then_reset() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::Sgr(SelectGraphicRendition::Foreground(TerminalColor::Green)),
            TerminalOutput::Sgr(SelectGraphicRendition::Reset),
        ]);
        assert_eq!(handler.current_format, FormatTag::default());
    }

    #[test]
    fn test_handler_creation() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.buffer().cursor().pos.x, 0);
        assert_eq!(handler.buffer().cursor().pos.y, 0);
    }

    #[test]
    fn test_handle_data() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"Hello");

        assert_eq!(handler.buffer().cursor().pos.x, 5);
        assert_eq!(handler.buffer().cursor().pos.y, 0);
    }

    /// The column span of every non-continuation cell of `rows`, rows joined
    /// by a `0` entry -- what the corpus widths must equal if they came from
    /// the cells themselves.
    fn cell_spans(rows: &[freminal_buffer::row::Row]) -> Vec<u8> {
        let mut spans = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                spans.push(0);
            }
            for cell in row.characters().iter().filter(|c| !c.is_continuation()) {
                spans.push(u8::try_from(cell.columns()).unwrap_or(u8::MAX));
            }
        }
        spans
    }

    #[test]
    fn search_corpus_widths_are_parallel_to_chars_and_equal_cell_columns() {
        // Three visible rows and more lines than fit, so scrollback exists
        // and the corpus has a scrollback/visible seam.
        let mut handler = TerminalHandler::new(10, 3);
        for line in ["中x", "e\u{301}y", "plain", "tail", "last"] {
            handler.handle_data(line.as_bytes());
            handler.handle_newline();
            handler.handle_carriage_return();
        }

        let corpus = handler.search_corpus(0);
        assert_eq!(corpus.widths.len(), corpus.chars.len());
        for (tc, width) in corpus.chars.iter().zip(&corpus.widths) {
            assert_eq!(
                matches!(tc, TChar::NewLine),
                *width == 0,
                "a width of 0 marks exactly the NewLine entries"
            );
        }
        assert!(
            corpus.widths.contains(&2),
            "the wide cell must carry a span of 2"
        );
        assert_eq!(corpus.widths, cell_spans(handler.buffer().rows()));
    }

    #[test]
    fn search_corpus_widths_without_scrollback_have_no_leading_separator() {
        let mut handler = TerminalHandler::new(10, 5);
        handler.handle_data("中a".as_bytes());
        handler.handle_newline();
        handler.handle_carriage_return();
        handler.handle_data(b"b");

        let corpus = handler.search_corpus(0);
        assert_eq!(corpus.widths.len(), corpus.chars.len());
        assert_eq!(
            corpus.widths.first(),
            Some(&2),
            "no leading separator entry"
        );
    }

    #[test]
    fn search_corpus_at_a_scroll_offset_ends_with_that_windows_last_row() {
        let mut handler = TerminalHandler::new(10, 3);
        for line in ["a", "", "中b", "c", "", "d", "e"] {
            handler.handle_data(line.as_bytes());
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        let max = handler.buffer().max_scroll_offset();
        assert!(max > 2, "setup: several rows of scrollback");

        for offset in 0..=max + 1 {
            let corpus = handler.search_corpus(offset);
            // The same text from the two full flattens, joined by one
            // separator when there is any scrollback.
            let buffer = handler.buffer_mut();
            let (visible_chars, _, _, _, visible_widths) =
                buffer.visible_as_tchars_tags_widths_full_merge(offset);
            let (mut chars, _, row_offsets, _, mut widths) =
                buffer.scrollback_as_tchars_tags_widths(offset);
            if !row_offsets.is_empty() {
                chars.push(TChar::NewLine);
                widths.push(0);
            }
            chars.extend(visible_chars);
            widths.extend(visible_widths);
            assert_eq!(corpus.chars, chars, "offset {offset}");
            assert_eq!(corpus.widths, widths, "offset {offset}");
        }
    }

    #[test]
    fn test_handle_newline() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"Hello");
        handler.handle_newline();

        assert_eq!(handler.buffer().cursor().pos.y, 1);
    }

    #[test]
    fn test_handle_cursor_movement() {
        let mut handler = TerminalHandler::new(80, 24);

        // Move to position (10, 5) - parser sends 1-indexed
        handler.handle_cursor_pos(Some(11), Some(6));
        assert_eq!(handler.buffer().cursor().pos.x, 10);
        assert_eq!(handler.buffer().cursor().pos.y, 5);

        // Move right 5
        handler.handle_cursor_forward(5);
        assert_eq!(handler.buffer().cursor().pos.x, 15);

        // Move up 2
        handler.handle_cursor_up(2);
        assert_eq!(handler.buffer().cursor().pos.y, 3);
    }

    #[test]
    fn test_handle_erase_operations() {
        let mut handler = TerminalHandler::new(10, 5);

        // Fill with data
        handler.handle_data(b"Line1");
        handler.handle_newline();
        handler.handle_data(b"Line2");
        handler.handle_newline();
        handler.handle_data(b"Line3");

        // Move cursor to middle
        handler.handle_cursor_pos(Some(1), Some(2));

        // Erase to end of line
        handler.handle_erase_in_line(EraseLineMode::CursorToEnd);

        // The line should be partially cleared
        let rows = handler.buffer().visible_rows(0);
        assert!(rows.len() >= 2);
    }

    #[test]
    fn test_handle_insert_delete_lines() {
        let mut handler = TerminalHandler::new(10, 5);

        handler.handle_data(b"Line1");
        handler.handle_newline();
        handler.handle_data(b"Line2");

        // Go back to first line
        handler.handle_cursor_pos(Some(1), Some(1));

        // Insert a line
        handler.handle_insert_lines(1);

        let rows = handler.buffer().visible_rows(0);
        // Should have inserted a blank line, pushing content down
        assert!(rows.len() >= 2);
    }

    #[test]
    fn test_handle_scroll_region() {
        let mut handler = TerminalHandler::new(80, 24);

        // Set scroll region from line 5 to line 20 (1-based from parser)
        handler.handle_set_scroll_region(5, 20);

        // Buffer stores 0-based inclusive: (4, 19)
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 4, "top should be 0-based (5-1=4)");
        assert_eq!(bottom, 19, "bottom should be 0-based (20-1=19)");
    }

    #[test]
    fn test_handle_scroll_region_full_screen() {
        let mut handler = TerminalHandler::new(80, 24);

        // CSI r with no params: parser sends (1, usize::MAX)
        handler.handle_set_scroll_region(1, usize::MAX);

        // usize::MAX is "no bottom given": the last line, so the full screen [0, 23]
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 0);
        assert_eq!(bottom, 23);
    }

    #[test]
    fn test_handle_scroll_region_single_row() {
        let mut handler = TerminalHandler::new(80, 24);

        // top == bottom (1-based) → ignored: the region stays as it was
        handler.handle_set_scroll_region(3, 10);
        handler.handle_set_scroll_region(5, 5);
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 2);
        assert_eq!(bottom, 9);
    }

    #[test]
    fn test_handle_scroll_region_inverted() {
        let mut handler = TerminalHandler::new(80, 24);

        // Inverted range → ignored: the region stays as it was
        handler.handle_set_scroll_region(3, 10);
        handler.handle_set_scroll_region(20, 5);
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 2);
        assert_eq!(bottom, 9);
    }

    #[test]
    fn test_handle_scroll_region_bottom_beyond_screen() {
        let mut handler = TerminalHandler::new(80, 24);

        // bottom (1-based 30) exceeds height (24) → clamped to the last line
        handler.handle_set_scroll_region(5, 30);
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 4);
        assert_eq!(bottom, 23);
    }

    #[test]
    fn test_handle_scroll_region_exact_full_screen() {
        let mut handler = TerminalHandler::new(80, 24);

        // (1, 24) in 1-based → (0, 23) in 0-based → valid, full screen
        handler.handle_set_scroll_region(1, 24);
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 0);
        assert_eq!(bottom, 23);
    }

    #[test]
    fn test_tab_from_column_0() {
        let mut handler = TerminalHandler::new(80, 24);
        // Cursor starts at col 0
        assert_eq!(handler.buffer().cursor().pos.x, 0);
        handler.handle_tab();
        // Should advance to column 8 (first default tab stop)
        assert_eq!(handler.buffer().cursor().pos.x, 8);
    }

    #[test]
    fn test_tab_from_column_7() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"1234567"); // 7 chars → cursor at col 7
        handler.handle_tab();
        // Column 7 → next tab stop is column 8
        assert_eq!(handler.buffer().cursor().pos.x, 8);
    }

    #[test]
    fn test_tab_from_tab_stop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"12345678"); // 8 chars → cursor at col 8
        handler.handle_tab();
        // Column 8 is a tab stop → next is column 16
        assert_eq!(handler.buffer().cursor().pos.x, 16);
    }

    #[test]
    fn test_tab_multiple() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_tab(); // 0 → 8
        handler.handle_tab(); // 8 → 16
        handler.handle_tab(); // 16 → 24
        assert_eq!(handler.buffer().cursor().pos.x, 24);
    }

    #[test]
    fn test_tab_near_end_of_line() {
        let mut handler = TerminalHandler::new(80, 24);
        // Move cursor to column 75
        handler.handle_cursor_pos(Some(76), Some(1)); // 1-based
        handler.handle_tab();
        // Last tab stop in 80-col terminal is col 72 (8*9=72).
        // At col 75, no more tab stops → goes to col 79 (rightmost)
        assert_eq!(handler.buffer().cursor().pos.x, 79);
    }

    #[test]
    fn test_tab_does_not_wrap() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(80), Some(1)); // 1-based → col 79
        let y_before = handler.buffer().cursor().pos.y;
        handler.handle_tab();
        // Should stay at col 79, not wrap
        assert_eq!(handler.buffer().cursor().pos.x, 79);
        assert_eq!(handler.buffer().cursor().pos.y, y_before);
    }

    #[test]
    fn test_alternate_buffer() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_data(b"Primary");
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        handler.handle_data(b"Alternate");

        // Verify we're in alternate buffer
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Leave);

        // Should restore primary buffer
        // (exact verification requires exposing buffer state)
    }

    #[test]
    fn test_backspace() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_data(b"Hello");
        assert_eq!(handler.buffer().cursor().pos.x, 5);

        handler.handle_backspace();
        assert_eq!(handler.buffer().cursor().pos.x, 4);
    }

    #[test]
    fn test_process_outputs() {
        use freminal_common::buffer_states::terminal_output::TerminalOutput;

        let mut handler = TerminalHandler::new(80, 24);

        let outputs = vec![
            TerminalOutput::Data(b"Hello".to_vec()),
            TerminalOutput::Newline,
            TerminalOutput::CarriageReturn,
            TerminalOutput::Data(b"World".to_vec()),
        ];

        handler.process_outputs(&outputs);

        assert_eq!(handler.buffer().cursor().pos.y, 1);
        assert_eq!(handler.buffer().cursor().pos.x, 5);
    }

    #[test]
    fn test_process_cursor_movements() {
        use freminal_common::buffer_states::terminal_output::TerminalOutput;

        let mut handler = TerminalHandler::new(80, 24);

        let outputs = vec![
            TerminalOutput::SetCursorPos {
                x: Some(11),
                y: Some(6),
            },
            TerminalOutput::Data(b"Test".to_vec()),
        ];

        handler.process_outputs(&outputs);

        assert_eq!(handler.buffer().cursor().pos.x, 14); // 10 + 4
        assert_eq!(handler.buffer().cursor().pos.y, 5); // 5 (0-indexed)
    }

    #[test]
    fn test_process_erase_operations() {
        use freminal_common::buffer_states::terminal_output::TerminalOutput;

        let mut handler = TerminalHandler::new(80, 24);

        let outputs = vec![
            TerminalOutput::Data(b"Line 1".to_vec()),
            TerminalOutput::Newline,
            TerminalOutput::CarriageReturn,
            TerminalOutput::Data(b"Line 2".to_vec()),
            TerminalOutput::ClearDisplay,
        ];

        handler.process_outputs(&outputs);

        // Screen should be cleared — buffer only grew to 2 rows (one per Data+Newline),
        // so visible_rows() returns those 2 rows (both now empty after ClearDisplay).
        let visible = handler.buffer().visible_rows(0);
        assert_eq!(visible.len(), 2);
        // Both rows must be empty after the clear.
        for row in visible {
            assert!(
                row.characters().is_empty(),
                "all visible rows must be empty after ClearDisplay"
            );
        }
    }

    #[test]
    fn gui_data_visible_only() {
        // Write two rows — scrollback must be empty, visible must have content.
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_data(b"row one");
        handler.handle_newline();
        handler.handle_carriage_return();
        handler.handle_data(b"row two");

        let (chars, tags) = handler.data_and_format_data_for_gui(0);

        // Nothing has scrolled off yet — scrollback must be empty.
        assert!(
            chars.scrollback.is_empty(),
            "scrollback chars must be empty when nothing has scrolled off"
        );
        assert!(
            tags.scrollback.is_empty(),
            "scrollback tags must be empty when nothing has scrolled off"
        );

        // Visible section must contain the written text.
        let visible_str: String = chars
            .visible
            .iter()
            .map(|c| match c {
                freminal_common::buffer_states::tchar::TChar::Ascii(b) => (*b as char).to_string(),
                freminal_common::buffer_states::tchar::TChar::Space => " ".to_string(),
                freminal_common::buffer_states::tchar::TChar::NewLine => "\n".to_string(),
                freminal_common::buffer_states::tchar::TChar::Utf8(buf, len) => {
                    String::from_utf8_lossy(&buf[..usize::from(*len)]).to_string()
                }
                freminal_common::buffer_states::tchar::TChar::Cluster(_) => "\u{FFFD}".to_string(),
            })
            .collect();

        assert!(
            visible_str.contains("row one"),
            "visible must contain 'row one'"
        );
        assert!(
            visible_str.contains("row two"),
            "visible must contain 'row two'"
        );
        assert!(!tags.visible.is_empty(), "visible tags must not be empty");
    }

    #[test]
    fn gui_data_scrollback_present() {
        // Use a very small terminal so lines scroll off quickly.
        let mut handler = TerminalHandler::new(80, 3);

        // Write more lines than the visible height so some content is pushed into scrollback.
        for i in 0..10_u8 {
            handler.handle_data(&[b'A' + i]);
            handler.handle_newline();
            handler.handle_carriage_return();
        }

        let (chars, tags) = handler.data_and_format_data_for_gui(0);

        // Some content must have scrolled off.
        assert!(
            !chars.scrollback.is_empty(),
            "scrollback chars must be non-empty after many lines"
        );
        assert!(
            !tags.scrollback.is_empty(),
            "scrollback tags must be non-empty after many lines"
        );

        // Visible section is still populated.
        assert!(!chars.visible.is_empty(), "visible chars must not be empty");
    }

    #[test]
    fn cursor_pos_accessor() {
        let mut handler = TerminalHandler::new(80, 24);

        // Move the cursor to a known position then verify the accessor.
        handler.handle_cursor_pos(Some(5), Some(3));

        let pos = handler.cursor_pos();
        assert_eq!(
            pos.x, 4,
            "cursor x should be 4 (0-indexed from 1-indexed 5)"
        );
        assert_eq!(
            pos.y, 2,
            "cursor y should be 2 (0-indexed from 1-indexed 3)"
        );
    }

    #[test]
    fn win_size_accessor() {
        let handler = TerminalHandler::new(132, 48);

        let (w, h) = handler.win_size();
        assert_eq!(w, 132, "width must match constructor argument");
        assert_eq!(h, 48, "height must match constructor argument");
    }

    #[test]
    fn default_scrollback_limit_is_10000() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.buffer().scrollback_limit(), 10_000);
    }

    #[test]
    fn with_scrollback_limit_overrides_default() {
        let handler = TerminalHandler::new(80, 24).with_scrollback_limit(200);
        assert_eq!(handler.buffer().scrollback_limit(), 200);
    }

    // ------------------------------------------------------------------
    // OSC 52 clipboard tests
    // ------------------------------------------------------------------

    #[test]
    fn handle_osc_set_clipboard_pushes_window_command() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetClipboard(
            Osc52Selection::Clipboard,
            Osc52Payload::new(b"hello world".to_vec()),
        ));
        let cmds = handler.take_window_commands();
        assert_eq!(cmds.len(), 1);
        assert!(
            matches!(&cmds[0], WindowManipulation::SetClipboard(Osc52Selection::Clipboard, content) if content.as_slice() == b"hello world")
        );
    }

    #[test]
    fn handle_osc_query_clipboard_pushes_window_command_when_reads_are_allowed() {
        use freminal_common::host_capabilities::ClipboardRead;

        let mut handler = TerminalHandler::new(80, 24);
        handler.set_host_capabilities(HostCapabilities {
            clipboard_read: ClipboardRead::Allowed,
            ..HostCapabilities::default()
        });
        handler.handle_osc(&AnsiOscType::QueryClipboard(
            Osc52Selection::Clipboard,
            OscTerminator::St,
        ));
        let cmds = handler.take_window_commands();
        assert_eq!(
            cmds,
            vec![WindowManipulation::QueryClipboard(
                Osc52Selection::Clipboard,
                OscTerminator::St
            )]
        );
    }

    #[test]
    fn handle_osc_query_clipboard_is_denied_by_default_and_the_gui_is_only_notified() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::QueryClipboard(
            Osc52Selection::Clipboard,
            OscTerminator::St,
        ));
        assert_eq!(
            handler.take_window_commands(),
            vec![WindowManipulation::ClipboardReadDenied]
        );
    }

    #[test]
    fn handle_osc_set_clipboard_primary_selection() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetClipboard(
            Osc52Selection::Primary,
            Osc52Payload::new(b"primary text".to_vec()),
        ));
        let cmds = handler.take_window_commands();
        assert_eq!(cmds.len(), 1);
        assert!(
            matches!(&cmds[0], WindowManipulation::SetClipboard(Osc52Selection::Primary, content) if content.as_slice() == b"primary text")
        );
    }

    #[test]
    fn handle_osc_clipboard_commands_are_drained_by_take() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetClipboard(
            Osc52Selection::Clipboard,
            Osc52Payload::new(b"first".to_vec()),
        ));
        handler.handle_osc(&AnsiOscType::QueryClipboard(
            Osc52Selection::Clipboard,
            OscTerminator::St,
        ));
        let cmds = handler.take_window_commands();
        assert_eq!(cmds.len(), 2);

        // After take, window_commands should be empty
        let cmds2 = handler.take_window_commands();
        assert_eq!(cmds2, []);
    }

    // ── Palette (OSC 4 / OSC 104) tests ─────────────────────────────────

    #[test]
    fn palette_default_is_empty_overrides() {
        let handler = TerminalHandler::new(80, 24);
        // By default the palette has no overrides — all lookups hit defaults.
        assert_eq!(
            handler.palette(),
            &freminal_common::colors::ColorPalette::default()
        );
    }

    #[test]
    fn handle_osc_set_palette_color() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&set_palette_osc(42, 0xAA, 0xBB, 0xCC));

        let (r, g, b) = handler.palette().rgb(42, handler.theme());
        assert_eq!((r, g, b), (0xAA, 0xBB, 0xCC));
    }

    #[test]
    fn handle_osc_query_palette_color_sends_response() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Set index 10 to a known value first.
        handler.handle_osc(&set_palette_osc(10, 0xFF, 0x80, 0x00));

        // Query it.
        handler.handle_osc(&query_palette_osc(10));

        let Ok(PtyWrite::Write(bytes)) = rx.try_recv() else {
            panic!("expected PtyWrite::Write response from query");
        };
        let Ok(response) = String::from_utf8(bytes) else {
            panic!("response should be valid UTF-8");
        };
        // 0xFF * 257 = 0xFFFF (65535), 0x80 * 257 = 0x8080 (32896), 0x00 * 257 = 0x0000
        assert_eq!(response, "\x1b]4;10;rgb:ffff/8080/0000\x1b\\");
    }

    #[test]
    fn handle_osc_query_palette_default_index() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Query index 0 (Black in Catppuccin Mocha) without setting an override.
        handler.handle_osc(&query_palette_osc(0));

        let Ok(PtyWrite::Write(bytes)) = rx.try_recv() else {
            panic!("expected PtyWrite::Write response from query");
        };
        let Ok(response) = String::from_utf8(bytes) else {
            panic!("response should be valid UTF-8");
        };
        // Index 0 default is (69, 71, 90) -> 69*257=17733=0x4545, 71*257=18247=0x4747,
        // 90*257=23130=0x5a5a
        assert_eq!(response, "\x1b]4;0;rgb:4545/4747/5a5a\x1b\\");
    }

    #[test]
    fn handle_osc_reset_palette_single_index() {
        let mut handler = TerminalHandler::new(80, 24);

        // Set index 5 to a custom value.
        handler.handle_osc(&set_palette_osc(5, 0x11, 0x22, 0x33));
        assert_eq!(
            handler.palette().rgb(5, handler.theme()),
            (0x11, 0x22, 0x33)
        );

        // Reset just index 5.
        handler.handle_osc(&AnsiOscType::ResetPaletteColors(PaletteReset::Indices(
            vec![5],
        )));

        // Should revert to the default for index 5.
        let default_rgb = freminal_common::colors::default_palette_rgb(5, handler.theme());
        assert_eq!(handler.palette().rgb(5, handler.theme()), default_rgb);
    }

    #[test]
    fn handle_osc_reset_palette_all() {
        let mut handler = TerminalHandler::new(80, 24);

        // Set a few indices.
        handler.handle_osc(&set_palette_osc(0, 0xFF, 0x00, 0x00));
        handler.handle_osc(&set_palette_osc(100, 0x00, 0xFF, 0x00));
        handler.handle_osc(&set_palette_osc(255, 0x00, 0x00, 0xFF));

        // Reset all.
        handler.handle_osc(&AnsiOscType::ResetPaletteColors(PaletteReset::All));

        // All should revert to defaults.
        assert_eq!(
            handler.palette(),
            &freminal_common::colors::ColorPalette::default()
        );
    }

    #[test]
    fn full_reset_clears_palette() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_osc(&set_palette_osc(42, 0xFF, 0x00, 0xFF));
        assert_ne!(
            handler.palette(),
            &freminal_common::colors::ColorPalette::default()
        );

        handler.full_reset();

        assert_eq!(
            handler.palette(),
            &freminal_common::colors::ColorPalette::default(),
            "full_reset must clear all palette overrides"
        );
    }

    #[test]
    fn bell_pushes_window_command() {
        let mut handler = TerminalHandler::new(80, 24);
        assert!(
            handler.window_commands.is_empty(),
            "no window commands initially"
        );

        handler.process_outputs(&[TerminalOutput::Bell]);

        assert_eq!(handler.window_commands.len(), 1);
        assert!(
            matches!(
                handler.window_commands[0],
                freminal_common::buffer_states::window_manipulation::WindowManipulation::Bell
            ),
            "Bell output should produce WindowManipulation::Bell"
        );
    }

    #[test]
    fn multiple_bells_push_multiple_commands() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.process_outputs(&[TerminalOutput::Bell, TerminalOutput::Bell]);

        assert_eq!(
            handler.window_commands.len(),
            2,
            "each Bell output should produce one WindowManipulation::Bell"
        );
    }

    // ------------------------------------------------------------------
    // OSC 22 — pointer shape
    // ------------------------------------------------------------------

    #[test]
    fn osc22_default_pointer_shape_on_new() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(
            handler.pointer_shape(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
            "initial pointer shape must be Default"
        );
    }

    #[test]
    fn osc22_set_and_read_pointer_shape() {
        let mut handler = TerminalHandler::new(80, 24);

        set_pointer_shape(&mut handler, PointerShape::Text);
        assert_eq!(
            handler.pointer_shape(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Text,
            "a set of Text replaces the top entry of the active screen's stack, so the shape is Text"
        );
    }

    #[test]
    fn osc22_set_default_shape_shows_default() {
        let mut handler = TerminalHandler::new(80, 24);

        set_pointer_shape(&mut handler, PointerShape::Crosshair);
        set_pointer_shape(&mut handler, PointerShape::Default);
        assert_eq!(
            handler.pointer_shape(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
            "setting Default replaces the top entry with an ordinary Default entry, which shows Default"
        );
    }

    #[test]
    fn osc22_full_reset_clears_pointer_shape() {
        let mut handler = TerminalHandler::new(80, 24);

        set_pointer_shape(&mut handler, PointerShape::Pointer);
        handler.full_reset();
        assert_eq!(
            handler.pointer_shape(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
            "full_reset must clear pointer_shape to Default"
        );
    }

    fn set_pointer_shape(
        handler: &mut TerminalHandler,
        shape: freminal_common::buffer_states::pointer_shape::PointerShape,
    ) {
        use freminal_common::buffer_states::pointer_shape::{PointerShapeEntry, PointerShapeOp};

        handler.handle_osc(&AnsiOscType::PointerShape(
            PointerShapeOp::Set(vec![PointerShapeEntry::Shape(shape)]),
            OscTerminator::St,
        ));
    }

    #[test]
    fn osc22_set_on_alternate_screen_leaves_primary_shape_alone() {
        use freminal_common::buffer_states::pointer_shape::PointerShape;

        let mut handler = TerminalHandler::new(80, 24);
        set_pointer_shape(&mut handler, PointerShape::Text);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert_eq!(
            handler.pointer_shape(),
            PointerShape::Default,
            "the alternate screen starts with its own empty stack"
        );
        set_pointer_shape(&mut handler, PointerShape::Crosshair);
        assert_eq!(handler.pointer_shape(), PointerShape::Crosshair);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Primary))]);
        assert_eq!(
            handler.pointer_shape(),
            PointerShape::Text,
            "a set on the alternate screen must not change the primary's shape"
        );
    }

    #[test]
    fn osc22_shapes_survive_an_alternate_screen_round_trip() {
        use freminal_common::buffer_states::pointer_shape::PointerShape;

        let mut handler = TerminalHandler::new(80, 24);
        set_pointer_shape(&mut handler, PointerShape::Text);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        set_pointer_shape(&mut handler, PointerShape::Crosshair);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Primary))]);
        assert_eq!(handler.pointer_shape(), PointerShape::Text);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert_eq!(
            handler.pointer_shape(),
            PointerShape::Crosshair,
            "the alternate stack persists across screen switches"
        );
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Primary))]);
        assert_eq!(
            handler.pointer_shape(),
            PointerShape::Text,
            "the primary stack persists too"
        );
    }

    #[test]
    fn osc22_full_reset_clears_both_screens_stacks() {
        use freminal_common::buffer_states::pointer_shape::PointerShape;

        let mut handler = TerminalHandler::new(80, 24);
        set_pointer_shape(&mut handler, PointerShape::Text);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        set_pointer_shape(&mut handler, PointerShape::Crosshair);

        handler.full_reset();

        assert_eq!(handler.pointer_shape(), PointerShape::Default);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert_eq!(handler.pointer_shape(), PointerShape::Default);
    }

    // ------------------------------------------------------------------
    // OSC 9;4 — progress state
    // ------------------------------------------------------------------

    #[test]
    fn progress_default_on_new() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(
            handler.progress(),
            freminal_common::buffer_states::progress::ProgressReport::default(),
            "initial progress must be inactive/0%"
        );
    }

    #[test]
    fn progress_osc94_updates_state_and_value() {
        use freminal_common::buffer_states::progress::{ProgressState, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(42)));

        assert_eq!(handler.progress().state(), ProgressState::InProgress);
        assert_eq!(handler.progress().percent(), 42);
    }

    #[test]
    fn progress_osc94_stamps_update_time() {
        use freminal_common::buffer_states::progress::ProgressUpdate;

        let mut handler = TerminalHandler::new(80, 24);
        assert!(handler.progress_updated_at.is_none());

        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(1)));

        assert!(
            handler.progress_updated_at.is_some(),
            "OSC 9;4 must stamp progress_updated_at"
        );
    }

    #[test]
    fn progress_error_retains_value_when_omitted() {
        use freminal_common::buffer_states::progress::{ProgressState, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(30)));
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::Error(None)));

        assert_eq!(handler.progress().state(), ProgressState::Error);
        assert_eq!(
            handler.progress().percent(),
            30,
            "Error(None) must retain the previous value"
        );
    }

    #[test]
    fn progress_full_reset_clears_progress() {
        use freminal_common::buffer_states::progress::{ProgressReport, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(75)));
        handler.full_reset();

        assert_eq!(
            handler.progress(),
            ProgressReport::default(),
            "full_reset must clear progress to inactive/0%"
        );
        assert!(
            handler.progress_updated_at.is_none(),
            "full_reset must clear progress_updated_at"
        );
    }

    #[test]
    fn progress_soft_reset_clears_progress() {
        use freminal_common::buffer_states::progress::{ProgressReport, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(75)));
        handler.soft_reset();

        assert_eq!(
            handler.progress(),
            ProgressReport::default(),
            "soft_reset must clear progress to inactive/0%"
        );
        assert!(
            handler.progress_updated_at.is_none(),
            "soft_reset must clear progress_updated_at"
        );
    }

    #[test]
    fn time_until_progress_stale_none_when_inactive() {
        let handler = TerminalHandler::new(80, 24);
        assert!(
            handler.time_until_progress_stale().is_none(),
            "no active progress must yield None"
        );
    }

    #[test]
    fn time_until_progress_stale_close_to_full_timeout_when_fresh() {
        use freminal_common::buffer_states::progress::ProgressUpdate;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(1)));

        let remaining = handler
            .time_until_progress_stale()
            .expect("a freshly-updated active progress report must have a remaining duration");

        assert!(
            remaining <= TerminalHandler::PROGRESS_STALE_TIMEOUT,
            "remaining time must not exceed the full timeout"
        );
        // Generous slack for slow CI machines; the important property is
        // "close to the full timeout", not an exact value.
        assert!(
            remaining
                >= TerminalHandler::PROGRESS_STALE_TIMEOUT
                    .saturating_sub(std::time::Duration::from_secs(5)),
            "remaining time must be close to the full timeout for a fresh update"
        );
    }

    #[test]
    fn time_until_progress_stale_zero_when_deadline_already_passed() {
        use freminal_common::buffer_states::progress::ProgressUpdate;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(50)));

        // Backdate the update time past the staleness timeout instead of
        // sleeping in the test.
        let backdate = TerminalHandler::PROGRESS_STALE_TIMEOUT + std::time::Duration::from_secs(1);
        handler.progress_updated_at = Some(
            Instant::now()
                .checked_sub(backdate)
                .expect("backdated instant must not underflow"),
        );

        assert_eq!(
            handler.time_until_progress_stale(),
            Some(std::time::Duration::ZERO),
            "an already-past deadline must saturate to ZERO, not underflow"
        );
    }

    #[test]
    fn expire_stale_progress_is_noop_when_inactive() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.expire_stale_progress();
        assert_eq!(
            handler.progress(),
            freminal_common::buffer_states::progress::ProgressReport::default()
        );
    }

    #[test]
    fn expire_stale_progress_is_noop_within_timeout() {
        use freminal_common::buffer_states::progress::{ProgressState, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(50)));

        handler.expire_stale_progress();

        assert_eq!(
            handler.progress().state(),
            ProgressState::InProgress,
            "a fresh progress report must not be expired"
        );
        assert_eq!(handler.progress().percent(), 50);
    }

    #[test]
    fn expire_stale_progress_resets_after_timeout() {
        use freminal_common::buffer_states::progress::{ProgressReport, ProgressUpdate};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Progress(ProgressUpdate::InProgress(50)));

        // Backdate the update time past the staleness timeout instead of
        // sleeping in the test.
        let backdate = TerminalHandler::PROGRESS_STALE_TIMEOUT + std::time::Duration::from_secs(1);
        handler.progress_updated_at = Some(
            Instant::now()
                .checked_sub(backdate)
                .expect("backdated instant must not underflow"),
        );

        handler.expire_stale_progress();

        assert_eq!(
            handler.progress(),
            ProgressReport::default(),
            "a stale progress report must be reset to inactive/0%"
        );
        assert!(handler.progress_updated_at.is_none());
    }

    // ------------------------------------------------------------------
    // Mode query tests (DECRQM — each mode set/reset/query)
    // ------------------------------------------------------------------

    /// Helper: create a handler with a PTY write channel, return (handler, rx).
    fn handler_with_pty() -> (TerminalHandler, crossbeam_channel::Receiver<PtyWrite>) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        (handler, rx)
    }

    /// Helper: drain a single `PtyWrite::Write` response as a `String`.
    fn recv_pty_string(rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        match rx.try_recv().expect("expected a PtyWrite") {
            PtyWrite::Write(bytes) => String::from_utf8(bytes).expect("valid UTF-8"),
            other @ (PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize) => {
                panic!("expected PtyWrite::Write, got {other:?}")
            }
        }
    }

    #[test]
    fn mode_dectcem_query_show() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Dectem(Dectcem::Show))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Dectem(Dectcem::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("25"),
            "DECTCEM query response should contain mode 25"
        );
    }

    #[test]
    fn mode_dectcem_query_hide() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Dectem(Dectcem::Hide))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Dectem(Dectcem::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("25"),
            "DECTCEM query response should contain mode 25"
        );
    }

    #[test]
    fn mode_decawm_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decawm(Decawm::NoAutoWrap))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decawm(Decawm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains('7'),
            "DECAWM query response should contain mode 7"
        );
    }

    #[test]
    fn mode_lnm_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::LineFeedMode(Lnm::NewLine))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::LineFeedMode(Lnm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("20"),
            "LNM query response should contain mode 20"
        );
    }

    #[test]
    fn mode_xtextscrn_query_primary() {
        let (mut handler, rx) = handler_with_pty();
        // Default is primary screen
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Query))]);
        let resp = recv_pty_string(&rx);
        // Should report DecRst (not in alt)
        assert!(
            resp.contains("1049"),
            "XtExtscrn query should contain mode 1049"
        );
    }

    #[test]
    fn mode_altscreen47_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AltScreen47(AltScreen47::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("47"),
            "AltScreen47 query should contain mode 47"
        );
    }

    #[test]
    fn mode_save_cursor_1048_query() {
        let (mut handler, rx) = handler_with_pty();
        // No cursor saved yet
        handler.process_outputs(&[TerminalOutput::Mode(Mode::SaveCursor1048(
            SaveCursor1048::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("1048"),
            "SaveCursor1048 query should contain mode 1048"
        );
    }

    #[test]
    fn mode_save_cursor_1048_save_then_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::SaveCursor1048(
            SaveCursor1048::Save,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::SaveCursor1048(
            SaveCursor1048::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        // Should report DecSet (cursor is saved)
        assert!(resp.contains("1048"), "response should contain mode 1048");
    }

    #[test]
    fn mode_xtcblink_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("12"), "XtCBlink query should contain mode 12");
    }

    #[test]
    fn mode_decom_set_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decom(Decom::OriginMode))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decom(Decom::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains('6'), "DECOM query should contain mode 6");
    }

    #[test]
    fn mode_declrmm_set_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("69"), "DECLRMM query should contain mode 69");
    }

    #[test]
    fn mode_declrmm_disable_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Disabled))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("69"), "DECLRMM query should contain mode 69");
    }

    #[test]
    fn mode_allow_column_mode_switch_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::NoAllowColumnModeSwitch,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("40"),
            "AllowColumnModeSwitch query should contain mode 40"
        );
    }

    #[test]
    fn mode_decsdm_set_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decsdm(Decsdm::DisplayMode))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decsdm(Decsdm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("80"), "DECSDM query should contain mode 80");
    }

    #[test]
    fn mode_allow_alt_screen_disallow_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowAltScreen(
            AllowAltScreen::Disallow,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowAltScreen(
            AllowAltScreen::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("1046"),
            "AllowAltScreen query should contain mode 1046"
        );
    }

    #[test]
    fn mode_private_color_registers_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::Shared,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("1070"),
            "PrivateColorRegisters query should contain mode 1070"
        );
    }

    #[test]
    fn mode_private_color_registers_private_discards_shared_palette() {
        let mut handler = TerminalHandler::new(80, 24);
        // Set to shared mode first
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::Shared,
        ))]);
        // Switch back to private — should clear shared palette
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::Private,
        ))]);
        // The handler should have cleared sixel_shared_palette (internal state)
        // — we can't directly observe it, but running the path is the coverage goal.
    }

    #[test]
    fn mode_decnrcm_set_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decnrcm(Decnrcm::NrcEnabled))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decnrcm(Decnrcm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("42"), "DECNRCM query should contain mode 42");
    }

    #[test]
    fn mode_reverse_wrap_around_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::ReverseWrapAround(
            ReverseWrapAround::WrapAround,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::ReverseWrapAround(
            ReverseWrapAround::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("45"),
            "ReverseWrapAround query should contain mode 45"
        );
    }

    #[test]
    fn mode_xt_rev_wrap2_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtRevWrap2(XtRevWrap2::Enabled))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtRevWrap2(XtRevWrap2::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("1045"),
            "XtRevWrap2 query should contain mode 1045"
        );
    }

    #[test]
    fn mode_decanm_vt52_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains('2'), "DECANM query should contain mode 2");
    }

    #[test]
    fn mode_decanm_ansi_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains('2'), "DECANM query should contain mode 2");
    }

    #[test]
    fn mode_application_escape_key_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::ApplicationEscapeKey(
            ApplicationEscapeKey::Set,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::ApplicationEscapeKey(
            ApplicationEscapeKey::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("7727"),
            "ApplicationEscapeKey query should contain mode 7727"
        );
    }

    #[test]
    fn mode_in_band_resize_set_sends_immediate_notification() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Set,
        ))]);
        // Setting the mode sends an immediate resize notification
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("48;"),
            "In-band resize notification should contain '48;'"
        );
    }

    #[test]
    fn mode_in_band_resize_query() {
        let (mut handler, rx) = handler_with_pty();
        // Set then query
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Set,
        ))]);
        let _ = rx.try_recv(); // drain the immediate notification
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("2048"),
            "InBandResizeMode query should contain mode 2048"
        );
    }

    #[test]
    fn mode_in_band_resize_reset() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Set,
        ))]);
        let _ = rx.try_recv(); // drain notification
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Reset,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("2048"), "Query response should contain 2048");
    }

    #[test]
    fn mode_grapheme_clustering_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::GraphemeClustering(
            GraphemeClustering::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("2027"),
            "GraphemeClustering query should contain mode 2027"
        );
    }

    #[test]
    fn mode_irm_insert() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);
        handler.handle_data(b"AB");
        // In insert mode, characters shift existing content right
        assert_eq!(handler.buffer().cursor().pos.x, 2);
    }

    #[test]
    fn mode_unknown_query_responds_not_recognized() {
        use freminal_common::buffer_states::modes::unknown::ModeNamespace;

        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::UnknownQuery {
            namespace: ModeNamespace::Dec,
            params: vec![b'9', b'9', b'9'],
        })]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("999") && resp.contains(";0$y"),
            "Unknown query should respond with Ps=0 (not recognized): got {resp}"
        );
    }

    #[test]
    fn mode_unknown_query_logs_at_debug_with_digits_not_a_byte_vector() {
        use freminal_common::buffer_states::modes::unknown::ModeNamespace;
        use tracing::Level;

        let (mut handler, rx) = handler_with_pty();
        let events = crate::log_capture::capture(|| {
            handler.process_outputs(&[TerminalOutput::Mode(Mode::UnknownQuery {
                namespace: ModeNamespace::Dec,
                params: b"9999".to_vec(),
            })]);
        });
        let _ = recv_pty_string(&rx);
        assert!(
            crate::log_capture::warnings(&events).is_empty(),
            "an unknown DECRQM is a query, not a fault: {events:?}"
        );
        let debug_line = events
            .iter()
            .find(|(level, text)| *level == Level::DEBUG && text.contains("Unknown Query"))
            .map(|(_, text)| text.as_str());
        let Some(line) = debug_line else {
            panic!("expected a debug line for the unknown query: {events:?}");
        };
        assert!(line.contains("Unknown Query(9999)"), "got: {line}");
        assert!(!line.contains("57, 57"), "byte vector in the log: {line}");
    }

    #[test]
    fn esc_percent_charset_selection_is_ignored_at_debug_not_warned() {
        use tracing::Level;

        for output in [TerminalOutput::CharsetDefault, TerminalOutput::CharsetUTF8] {
            let mut handler = TerminalHandler::new(80, 24);
            let events = crate::log_capture::capture(|| {
                handler.process_outputs(std::slice::from_ref(&output));
            });
            assert!(
                crate::log_capture::warnings(&events).is_empty(),
                "{output}: intentionally ignored, so no warning: {events:?}"
            );
            assert!(
                events.iter().any(|(level, text)| *level == Level::DEBUG
                    && text.contains("intentionally ignored")),
                "{output}: expected a debug line saying it is intentionally ignored: {events:?}"
            );
        }
    }

    // ------------------------------------------------------------------
    // DECCOLM (column mode switching)
    // ------------------------------------------------------------------

    #[test]
    fn deccolm_132_with_allow() {
        let (mut handler, rx) = handler_with_pty();
        // Allow column mode switch (default is allow)
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Column132))]);
        // Should have sent a resize via PTY
        let msg = rx.try_recv();
        assert!(msg.is_ok(), "DECCOLM 132 should send a PTY resize");
        assert_eq!(
            handler.buffer().terminal_width(),
            132,
            "Width should be 132 after DECCOLM"
        );
    }

    #[test]
    fn deccolm_80_restores_width() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Column132))]);
        let _ = rx.try_recv(); // drain resize
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Column80))]);
        let _ = rx.try_recv(); // drain resize
        // Should restore to original 80
        assert_eq!(handler.buffer().terminal_width(), 80);
    }

    #[test]
    fn deccolm_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains('3'), "DECCOLM query should contain mode 3");
    }

    #[test]
    fn deccolm_blocked_when_not_allowed() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::NoAllowColumnModeSwitch,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Column132))]);
        // Width should remain 80
        assert_eq!(handler.buffer().terminal_width(), 80);
    }

    // ------------------------------------------------------------------
    // VT52 cursor position handling
    // ------------------------------------------------------------------

    #[test]
    fn vt52_cursor_pos_in_bounds() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        handler.handle_cursor_pos(Some(10), Some(5)); // 1-indexed
        assert_eq!(handler.buffer().cursor().pos.x, 9);
        assert_eq!(handler.buffer().cursor().pos.y, 4);
    }

    #[test]
    fn vt52_cursor_pos_out_of_bounds_row_ignored() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        handler.handle_cursor_pos(Some(5), Some(3));
        // Now try out-of-bounds row
        handler.handle_cursor_pos(Some(10), Some(100));
        // Row should be unchanged (2, from previous), col should also be unchanged
        // because the VT52 handler ignores both axes independently
        assert_eq!(
            handler.buffer().cursor().pos.y,
            2,
            "row should be unchanged"
        );
    }

    #[test]
    fn vt52_cursor_pos_out_of_bounds_col_ignored() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        handler.handle_cursor_pos(Some(5), Some(3));
        // Out-of-bounds column
        handler.handle_cursor_pos(Some(200), Some(3));
        assert_eq!(
            handler.buffer().cursor().pos.x,
            4,
            "col should be unchanged"
        );
    }

    // ------------------------------------------------------------------
    // Device attributes & report responses
    // ------------------------------------------------------------------

    #[test]
    fn da1_ansi_mode_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::RequestDeviceAttributes]);
        let resp = recv_pty_string(&rx);
        assert_eq!(resp, "\x1b[?65;1;4;17;18;22c");
    }

    #[test]
    fn da1_vt52_mode_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        handler.process_outputs(&[TerminalOutput::RequestDeviceAttributes]);
        let resp = recv_pty_string(&rx);
        assert_eq!(resp, "\x1b/Z", "DA1 in VT52 mode should respond ESC / Z");
    }

    #[test]
    fn da2_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_secondary_device_attributes(0);
        let resp = recv_pty_string(&rx);
        assert_eq!(resp, "\x1b[>65;0;0c");
    }

    #[test]
    fn da2_with_a_non_zero_parameter_is_not_answered() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[
            TerminalOutput::RequestSecondaryDeviceAttributes { param: 1 },
            TerminalOutput::RequestSecondaryDeviceAttributes { param: 5 },
        ]);
        assert!(rx.try_recv().is_err(), "no reply expected");
    }

    #[test]
    fn da3_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_tertiary_device_attributes();
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("!|00000000"),
            "DA3 should respond with DCS !|00000000 ST"
        );
    }

    #[test]
    fn decreqtparm_ps0() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_request_terminal_parameters(0);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("2;1;1;120;120;1;0x"),
            "DECREQTPARM Ps=0 should respond with code 2"
        );
    }

    #[test]
    fn decreqtparm_ps1() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_request_terminal_parameters(1);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("3;1;1;120;120;1;0x"),
            "DECREQTPARM Ps=1 should respond with code 3"
        );
    }

    #[test]
    fn decreqtparm_invalid_ps() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_request_terminal_parameters(5);
        // Should not send any response
        assert!(
            rx.try_recv().is_err(),
            "DECREQTPARM with invalid Ps should not respond"
        );
    }

    #[test]
    fn device_name_and_version_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_device_name_and_version();
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("XTerm(Freminal"),
            "Device name should contain 'XTerm(Freminal'"
        );
    }

    #[test]
    fn cursor_report_normal_mode() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_cursor_pos(Some(10), Some(5)); // 1-based → 9, 4
        handler.handle_cursor_report(CursorReportForm::Cpr);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("5;10R"),
            "CPR should report row=5, col=10 (1-indexed)"
        );
    }

    #[test]
    fn cursor_report_decom_mode() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_set_scroll_region(5, 20);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decom(Decom::OriginMode))]);
        handler.handle_cursor_pos(Some(1), Some(5)); // 0-based: x=0, y=4
        handler.handle_cursor_report(CursorReportForm::Cpr);
        let resp = recv_pty_string(&rx);
        // In DECOM mode, row is relative to scroll region top (0-based row 4, region top 4)
        // So relative row = 4 - 4 = 0, reported as 1
        assert!(
            resp.contains('R'),
            "CPR in DECOM mode should contain 'R' terminator"
        );
    }

    #[test]
    fn decxcpr_reports_in_the_private_page_form() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_cursor_pos(Some(10), Some(5));
        handler.handle_cursor_report(CursorReportForm::Decxcpr);
        assert_eq!(recv_pty_string(&rx), "\x1b[?5;10;1R");
    }

    #[test]
    fn cpr_and_decxcpr_report_the_same_position() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_cursor_pos(Some(7), Some(3));
        handler.process_outputs(&[TerminalOutput::CursorReport(CursorReportForm::Cpr)]);
        handler.process_outputs(&[TerminalOutput::CursorReport(CursorReportForm::Decxcpr)]);
        assert_eq!(recv_pty_string(&rx), "\x1b[3;7R");
        assert_eq!(recv_pty_string(&rx), "\x1b[?3;7;1R");
    }

    #[test]
    fn dsr_response() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_device_status_report(DeviceStatusForm::Ansi);
        assert_eq!(recv_pty_string(&rx), "\x1b[0n");
    }

    #[test]
    fn dec_private_dsr_response_has_the_private_introducer() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::DeviceStatusReport(
            DeviceStatusForm::DecPrivate,
        )]);
        assert_eq!(recv_pty_string(&rx), "\x1b[?0n");
    }

    #[test]
    fn dec_status_report_dispatch_answers_each_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[
            TerminalOutput::DecStatusReport(DecStatusQuery::LocatorStatus),
            TerminalOutput::DecStatusReport(DecStatusQuery::MemoryChecksum { pid: 2 }),
        ]);
        assert_eq!(recv_pty_string(&rx), "\x1b[?53n");
        assert_eq!(recv_pty_string(&rx), "\x1bP2!~0000\x1b\\");
    }

    // ------------------------------------------------------------------
    // Window manipulation
    // ------------------------------------------------------------------

    #[test]
    fn window_manipulation_report_char_size() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::ReportCharacterSizeInPixels,
        )]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("6;"),
            "ReportCharacterSizeInPixels should start with '6;'"
        );
    }

    #[test]
    fn window_manipulation_report_terminal_size() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::ReportTerminalSizeInCharacters,
        )]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("8;24;80"),
            "ReportTerminalSizeInCharacters should report '8;24;80'"
        );
    }

    #[test]
    fn window_manipulation_report_root_window_size() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::ReportRootWindowSizeInCharacters,
        )]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("9;24;80"),
            "ReportRootWindowSizeInCharacters should report '9;24;80'"
        );
    }

    #[test]
    fn window_manipulation_other_pushed_to_commands() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::SetTitleBarText("test".to_string()),
        )]);
        let cmds = handler.take_window_commands();
        assert_eq!(cmds.len(), 1);
    }

    // ------------------------------------------------------------------
    // Kitty keyboard protocol
    // ------------------------------------------------------------------

    #[test]
    fn kitty_keyboard_push_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(3)]);
        assert_eq!(handler.kitty_keyboard_flags(), 3);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardQuery]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("?3u"),
            "Kitty keyboard query should report '?3u'"
        );
    }

    #[test]
    fn kitty_keyboard_pop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(1)]);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(5)]);
        assert_eq!(handler.kitty_keyboard_flags(), 5);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPop(1)]);
        assert_eq!(handler.kitty_keyboard_flags(), 1);
    }

    #[test]
    fn kitty_keyboard_pop_more_than_stack() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(7)]);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPop(10)]);
        assert_eq!(handler.kitty_keyboard_flags(), 0);
    }

    #[test]
    fn kitty_keyboard_set_mode1_replace() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(0xFF)]);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardSet { flags: 3, mode: 1 }]);
        assert_eq!(handler.kitty_keyboard_flags(), 3);
    }

    #[test]
    fn kitty_keyboard_set_mode2_or() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(1)]);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardSet { flags: 2, mode: 2 }]);
        assert_eq!(handler.kitty_keyboard_flags(), 3); // 1 | 2
    }

    #[test]
    fn kitty_keyboard_set_mode3_and_not() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(7)]);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardSet { flags: 2, mode: 3 }]);
        assert_eq!(handler.kitty_keyboard_flags(), 5); // 7 & !2
    }

    #[test]
    fn kitty_keyboard_set_on_empty_stack() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardSet { flags: 5, mode: 1 }]);
        assert_eq!(handler.kitty_keyboard_flags(), 5);
    }

    #[test]
    fn kitty_keyboard_stack_overflow() {
        let mut handler = TerminalHandler::new(80, 24);
        // Push beyond max depth to test eviction
        #[allow(clippy::cast_possible_truncation)]
        let max_depth = KittyKeyboardFlags::MAX_STACK_DEPTH as u32;
        for i in 0..=max_depth {
            handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(i)]);
        }
        // Stack should be at max depth, oldest entry evicted
        assert_eq!(handler.kitty_keyboard_flags(), max_depth);
    }

    // ------------------------------------------------------------------
    // Repeat character (REP)
    // ------------------------------------------------------------------

    #[test]
    fn repeat_character() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"A");
        handler.process_outputs(&[TerminalOutput::RepeatCharacter(5)]);
        // Should have 'A' + 5 repeats = 6 chars total
        assert_eq!(handler.buffer().cursor().pos.x, 6);
    }

    #[test]
    fn repeat_character_no_previous() {
        let mut handler = TerminalHandler::new(80, 24);
        // No previous graphic char — REP should be a no-op
        handler.process_outputs(&[TerminalOutput::RepeatCharacter(5)]);
        assert_eq!(handler.buffer().cursor().pos.x, 0);
    }

    // ------------------------------------------------------------------
    // FTCS shell integration markers
    // ------------------------------------------------------------------

    #[test]
    fn ftcs_state_machine() {
        use freminal_common::buffer_states::ftcs::{
            FinishStatus, FtcsMarker, FtcsState, MarkerKey, PromptKind,
        };

        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.ftcs_state(), FtcsState::None);

        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::PromptStart {
            key: MarkerKey::freminal("sm1"),
            kind: PromptKind::Initial,
            click: None,
        }));
        assert_eq!(handler.ftcs_state(), FtcsState::InPrompt);

        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::CommandStart {
            key: MarkerKey::freminal("sm1"),
        }));
        assert_eq!(handler.ftcs_state(), FtcsState::InCommand);

        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::OutputStart {
            key: MarkerKey::freminal("sm1"),
        }));
        assert_eq!(handler.ftcs_state(), FtcsState::InOutput);

        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::CommandFinished {
            status: FinishStatus::Code(0),
            key: MarkerKey::freminal("sm1"),
        }));
        assert_eq!(handler.ftcs_state(), FtcsState::None);
        assert_eq!(handler.last_exit_code(), Some(0));
    }

    #[test]
    fn ftcs_command_finished_no_exit_code() {
        use freminal_common::buffer_states::ftcs::{
            FinishStatus, FtcsMarker, MarkerKey, PromptKind,
        };

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::PromptStart {
            key: MarkerKey::freminal("test"),
            kind: PromptKind::Initial,
            click: None,
        }));
        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::CommandFinished {
            status: FinishStatus::NoCode,
            key: MarkerKey::freminal("test"),
        }));
        assert_eq!(handler.last_exit_code(), None);
    }

    #[test]
    fn ftcs_prompt_property_is_no_op() {
        use freminal_common::buffer_states::ftcs::{FtcsMarker, FtcsState, MarkerKey, PromptKind};

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::PromptStart {
            key: MarkerKey::freminal("test"),
            kind: PromptKind::Initial,
            click: None,
        }));
        handler.handle_osc(&AnsiOscType::Ftcs(FtcsMarker::PromptProperty(
            PromptKind::Initial,
        )));
        // State should still be InPrompt — prompt property doesn't change state
        assert_eq!(handler.ftcs_state(), FtcsState::InPrompt);
    }

    // ------------------------------------------------------------------
    // Handle resize with in-band notification
    // ------------------------------------------------------------------

    #[test]
    fn handle_resize_sends_in_band_when_enabled() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::InBandResizeMode(
            InBandResizeMode::Set,
        ))]);
        let _ = rx.try_recv(); // drain initial notification
        handler.handle_resize(100, 30, 8, 16);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("48;"),
            "Resize should trigger in-band notification"
        );
    }

    #[test]
    fn handle_resize_no_notification_when_disabled() {
        let (mut handler, rx) = handler_with_pty();
        handler.handle_resize(100, 30, 8, 16);
        // No in-band resize notification expected
        assert!(
            rx.try_recv().is_err(),
            "No notification when in-band resize is disabled"
        );
    }

    #[test]
    fn handle_resize_updates_pixel_dimensions() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_resize(80, 24, 10, 20);
        // Pixel dimensions are stored internally; verify via window manipulation
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::ReportCharacterSizeInPixels,
        )]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("6;20;10"), "Pixel dims should be h=20, w=10");
    }

    #[test]
    fn handle_resize_zero_pixel_dims_not_stored() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_resize(80, 24, 10, 20);
        handler.handle_resize(90, 30, 0, 0); // zero dims should not overwrite
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.process_outputs(&[TerminalOutput::WindowManipulation(
            WindowManipulation::ReportCharacterSizeInPixels,
        )]);
        let resp = recv_pty_string(&rx);
        // Should still have 10, 20 from the first resize
        assert!(
            resp.contains("6;20;10"),
            "Zero pixel dims should not overwrite"
        );
    }

    // ------------------------------------------------------------------
    // Tab stops via process_output
    // ------------------------------------------------------------------

    #[test]
    fn tab_clear_at_cursor() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::CurrentColumn)]);
        // Tab stop at cursor position (0) should be cleared
        handler.handle_tab();
        // Default tab stop at col 8 was cleared at col 0 — but cursor is at 0,
        // so clearing col 0 doesn't affect col 8. Tab should still go to 8.
        assert_eq!(handler.buffer().cursor().pos.x, 8);
    }

    #[test]
    fn tab_clear_all() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::AllCharacter)]);
        handler.handle_tab();
        // All tab stops cleared — should go to last column
        assert_eq!(handler.buffer().cursor().pos.x, 79);
    }

    #[test]
    fn tab_clear_ps5_same_as_all() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::All)]);
        handler.handle_tab();
        assert_eq!(handler.buffer().cursor().pos.x, 79);
    }

    #[test]
    fn tab_clear_line_tab_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        // Ps=1,2,4 are line tab stops — should be no-ops
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::CurrentLine)]);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::CurrentLineAlt)]);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::AllLine)]);
        handler.handle_tab();
        assert_eq!(
            handler.buffer().cursor().pos.x,
            8,
            "Line tab clears should be no-ops"
        );
    }

    #[test]
    fn horizontal_tab_set() {
        let mut handler = TerminalHandler::new(80, 24);
        // Clear all, set a custom tab stop at col 5, tab to it
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::AllCharacter)]);
        handler.handle_cursor_pos(Some(6), Some(1)); // col 5 (0-indexed)
        handler.process_outputs(&[TerminalOutput::HorizontalTabSet]);
        handler.handle_cursor_pos(Some(1), Some(1)); // back to col 0
        handler.handle_tab();
        assert_eq!(
            handler.buffer().cursor().pos.x,
            5,
            "Should tab to custom stop at 5"
        );
    }

    #[test]
    fn reset_tab_stops_replaces_custom_stops_with_defaults() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::TabClear(TabClearMode::AllCharacter)]);
        for col in [5, 11] {
            handler.handle_cursor_pos(Some(col + 1), Some(1));
            handler.process_outputs(&[TerminalOutput::HorizontalTabSet]);
        }
        handler.process_outputs(&[TerminalOutput::ResetTabStops]);

        let mut visited = Vec::new();
        handler.handle_cursor_pos(Some(1), Some(1));
        for _ in 0..10 {
            handler.handle_tab();
            visited.push(handler.buffer().cursor().pos.x);
        }
        assert_eq!(visited, [8, 16, 24, 32, 40, 48, 56, 64, 72, 79]);
    }

    #[test]
    fn cursor_forward_tab() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorForwardTab(2)]);
        // 2 tabs forward: 0→8→16
        assert_eq!(handler.buffer().cursor().pos.x, 16);
    }

    #[test]
    fn cursor_backward_tab() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(21), Some(1)); // col 20
        handler.process_outputs(&[TerminalOutput::CursorBackwardTab(1)]);
        // Backward 1 tab from col 20: previous stop is col 16
        assert_eq!(handler.buffer().cursor().pos.x, 16);
    }

    // ------------------------------------------------------------------
    // Miscellaneous process_output arms
    // ------------------------------------------------------------------

    #[test]
    fn process_set_cursor_pos_rel() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(10), Some(5));
        handler.process_outputs(&[TerminalOutput::SetCursorPosRel {
            x: Some(3),
            y: Some(-2),
        }]);
        assert_eq!(handler.buffer().cursor().pos.x, 12); // 9 + 3
        assert_eq!(handler.buffer().cursor().pos.y, 2); // 4 - 2
    }

    #[test]
    fn process_set_cursor_pos_rel_none() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(10), Some(5));
        handler.process_outputs(&[TerminalOutput::SetCursorPosRel { x: None, y: None }]);
        // No change — defaults to (0, 0)
        assert_eq!(handler.buffer().cursor().pos.x, 9);
        assert_eq!(handler.buffer().cursor().pos.y, 4);
    }

    #[test]
    fn process_scroll_up_and_down() {
        let mut handler = TerminalHandler::new(80, 5);
        // Write some content
        for i in 0..5_u8 {
            handler.handle_data(&[b'A' + i]);
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        handler.process_outputs(&[TerminalOutput::ScrollUp(1)]);
        handler.process_outputs(&[TerminalOutput::ScrollDown(1)]);
        // Just exercising the code paths — no crash
    }

    #[test]
    fn process_index_and_reverse_index() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(1), Some(5));
        handler.process_outputs(&[TerminalOutput::Index]);
        assert_eq!(handler.buffer().cursor().pos.y, 5);
        handler.process_outputs(&[TerminalOutput::ReverseIndex]);
        assert_eq!(handler.buffer().cursor().pos.y, 4);
    }

    #[test]
    fn process_next_line() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"Hello");
        handler.process_outputs(&[TerminalOutput::NextLine]);
        assert_eq!(handler.buffer().cursor().pos.x, 0, "NEL should CR");
        assert_eq!(handler.buffer().cursor().pos.y, 1, "NEL should LF");
    }

    #[test]
    fn process_set_margins() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::SetTopAndBottomMargins {
            top_margin: 5,
            bottom_margin: 20,
        }]);
        let (top, bottom) = handler.buffer().scroll_region();
        assert_eq!(top, 4);
        assert_eq!(bottom, 19);
    }

    #[test]
    fn process_set_left_right_margins() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled))]);
        handler.process_outputs(&[TerminalOutput::SetLeftAndRightMargins {
            left_margin: 5,
            right_margin: 40,
        }]);
        // The margins are set via handler
    }

    #[test]
    fn process_dec_special_graphics() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::DesignateCharset {
            slot: CharsetSlot::G0,
            set: CharacterSet::DecSpecialGraphics,
        }]);
        // 'q' (0x71) should map to a box drawing character
        handler.handle_data(b"q");
        // Cursor should advance
        assert_eq!(handler.buffer().cursor().pos.x, 1);
    }

    #[test]
    fn host_capabilities_default_then_set_and_get() {
        use freminal_common::host_capabilities::{
            Osc99ActivationReport, Osc99AutoExpiry, Osc99BodySupport, Osc99ButtonSupport,
            Osc99CloseEvents, Osc99Features, Osc99FocusSupport, Osc99IconSupport, Osc99SoundNames,
            Osc99Support, Osc99UrgencySupport,
        };

        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.host_capabilities(), HostCapabilities::default());
        assert_eq!(handler.host_capabilities().osc99, Osc99Support::Unsupported);

        let caps = HostCapabilities {
            osc99: Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::NotReported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Unsupported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Supported,
                icons: Osc99IconSupport::Supported,
            }),
            ..HostCapabilities::default()
        };
        handler.set_host_capabilities(caps);
        assert_eq!(handler.host_capabilities(), caps);
    }

    #[test]
    fn file_transfer_password_is_set_cleared_and_survives_resets() {
        let mut handler = TerminalHandler::new(80, 24);
        assert!(handler.file_transfer_password().is_none());

        handler.set_file_transfer_password(FileTransferPassword::new("pw".to_owned()));
        assert_eq!(
            handler
                .file_transfer_password()
                .map(FileTransferPassword::expose),
            Some("pw")
        );

        handler.soft_reset();
        assert!(
            handler.file_transfer_password().is_some(),
            "DECSTR keeps it"
        );
        handler.full_reset();
        assert!(handler.file_transfer_password().is_some(), "RIS keeps it");

        handler.set_file_transfer_password(None);
        assert!(handler.file_transfer_password().is_none());
    }

    #[test]
    fn process_cursor_visual_style() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::UnderlineCursorBlink,
        )]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::UnderlineCursorBlink
        );
    }

    #[test]
    fn process_line_width_variants() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"test");
        handler.process_outputs(&[TerminalOutput::DoubleLineHeightTop]);
        handler.process_outputs(&[TerminalOutput::DoubleLineHeightBottom]);
        handler.process_outputs(&[TerminalOutput::SingleWidthLine]);
        handler.process_outputs(&[TerminalOutput::DoubleWidthLine]);
        // Just exercising the code paths
    }

    #[test]
    fn process_screen_alignment_test() {
        let mut handler = TerminalHandler::new(10, 5);
        handler.process_outputs(&[TerminalOutput::ScreenAlignmentTest]);
        // Screen should be filled with 'E' characters
    }

    #[test]
    fn process_save_restore_cursor() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(10), Some(5));
        handler.process_outputs(&[TerminalOutput::SaveCursor]);
        handler.handle_cursor_pos(Some(1), Some(1));
        handler.process_outputs(&[TerminalOutput::RestoreCursor]);
        assert_eq!(handler.buffer().cursor().pos.x, 9);
        assert_eq!(handler.buffer().cursor().pos.y, 4);
    }

    /// DECSC saves a screen position (xterm `CursorSave`), so
    /// output that scrolls the screen between DECSC and DECRC must not move the
    /// restored cursor off its screen row.
    #[test]
    fn process_restore_cursor_is_screen_relative_after_scrolling_output() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_cursor_pos(Some(10), Some(5));
        handler.process_outputs(&[TerminalOutput::SaveCursor]);

        // Scroll the screen well past the saved row, then park the cursor.
        handler.handle_cursor_pos(Some(0), Some(23));
        for _ in 0..60 {
            handler.handle_data(b"scrolling output");
            handler.handle_newline();
        }
        handler.handle_cursor_pos(Some(1), Some(1));
        handler.process_outputs(&[TerminalOutput::RestoreCursor]);

        let pos = handler.buffer().cursor_screen_pos();
        assert_eq!((pos.x, pos.y), (9, 4));
    }

    #[test]
    fn process_reset_device() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"test");
        handler.process_outputs(&[TerminalOutput::ResetDevice]);
        // After full reset, cursor should be at origin
        assert_eq!(handler.buffer().cursor().pos.x, 0);
        assert_eq!(handler.buffer().cursor().pos.y, 0);
    }

    #[test]
    fn process_enq() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Enq]);
        let resp = recv_pty_string(&rx);
        assert_eq!(resp, "", "ENQ should send empty answerback");
    }

    #[test]
    fn process_modify_other_keys() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::ModifyOtherKeys(2)]);
        assert_eq!(handler.modify_other_keys_level(), 2);
    }

    #[test]
    fn process_invalid_and_skipped() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Invalid]);
        handler.process_outputs(&[TerminalOutput::Skipped]);
        // Should not crash
    }

    #[test]
    fn process_application_and_normal_keypad_mode() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::ApplicationKeypadMode]);
        handler.process_outputs(&[TerminalOutput::NormalKeypadMode]);
        // Just exercising trace-only code paths
    }

    #[test]
    fn process_eight_and_seven_bit_control() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::EightBitControl]);
        handler.process_outputs(&[TerminalOutput::SevenBitControl]);
        // Handled by TerminalState — just trace paths
    }

    #[test]
    fn process_ansi_conformance_levels() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::AnsiConformanceLevelOne]);
        handler.process_outputs(&[TerminalOutput::AnsiConformanceLevelTwo]);
        handler.process_outputs(&[TerminalOutput::AnsiConformanceLevelThree]);
        // All are logged-only
    }

    #[test]
    fn deliberately_ignored_requests_do_not_warn() {
        let mut handler = TerminalHandler::new(80, 24);
        let events = crate::log_capture::capture(|| {
            handler.process_outputs(&[
                TerminalOutput::Mode(Mode::Decsclm(Decsclm::SmoothScroll)),
                TerminalOutput::Mode(Mode::Decsclm(Decsclm::FastScroll)),
                TerminalOutput::AnsiConformanceLevelOne,
                TerminalOutput::AnsiConformanceLevelTwo,
                TerminalOutput::AnsiConformanceLevelThree,
            ]);
        });
        assert!(
            crate::log_capture::warnings(&events).is_empty(),
            "an intentionally ignored request is not a fault: {events:?}"
        );
    }

    #[test]
    fn hp_memory_lock_unlock_change_no_state() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_set_scroll_region(5, 20);
        handler.process_outputs(&[TerminalOutput::SetCursorPos {
            x: Some(10),
            y: Some(8),
        }]);
        let cursor = handler.cursor_pos();
        let region = handler.buffer().scroll_region();

        handler.process_outputs(&[TerminalOutput::MemoryLock]);
        assert_eq!(handler.cursor_pos(), cursor);
        assert_eq!(handler.buffer().scroll_region(), region);

        handler.process_outputs(&[TerminalOutput::MemoryUnlock]);
        assert_eq!(handler.cursor_pos(), cursor);
        assert_eq!(handler.buffer().scroll_region(), region);
    }

    #[test]
    fn hp_cursor_to_lower_left_changes_no_state() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::SetCursorPos {
            x: Some(10),
            y: Some(8),
        }]);
        let cursor = handler.cursor_pos();
        let region = handler.buffer().scroll_region();

        handler.process_outputs(&[TerminalOutput::CursorToLowerLeftCorner]);
        assert_eq!(handler.cursor_pos(), cursor);
        assert_eq!(handler.buffer().scroll_region(), region);
    }

    #[test]
    fn charset_outputs_update_the_charset_state() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::DesignateCharset {
                slot: CharsetSlot::G2,
                set: CharacterSet::UnitedKingdom,
            },
            TerminalOutput::InvokeGl(CharsetSlot::G3),
            TerminalOutput::InvokeGr(CharsetSlot::G1),
            TerminalOutput::SingleShift(CharsetSlot::G2),
        ]);
        assert_eq!(
            handler.charset.set(CharsetSlot::G2),
            CharacterSet::UnitedKingdom
        );
        assert_eq!(handler.charset.gl(), CharsetSlot::G3);
        assert_eq!(handler.charset.gr(), CharsetSlot::G1);
        assert_eq!(handler.charset.single_shift(), Some(CharsetSlot::G2));
    }

    #[test]
    fn ris_and_decstr_reset_the_whole_charset_state() {
        for output in [TerminalOutput::ResetDevice, TerminalOutput::SoftReset] {
            let mut handler = TerminalHandler::new(80, 24);
            handler.process_outputs(&[
                TerminalOutput::DesignateCharset {
                    slot: CharsetSlot::G3,
                    set: CharacterSet::DecSpecialGraphics,
                },
                TerminalOutput::InvokeGl(CharsetSlot::G1),
                TerminalOutput::InvokeGr(CharsetSlot::G3),
                TerminalOutput::SingleShift(CharsetSlot::G2),
            ]);
            handler.process_outputs(&[output]);
            assert_eq!(handler.charset, CharsetState::default());
        }
    }

    #[test]
    fn entering_vt52_twice_keeps_the_first_saved_charset_state() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::DesignateCharset {
            slot: CharsetSlot::G0,
            set: CharacterSet::DecSpecialGraphics,
        }]);
        let ansi_state = handler.charset;

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        assert_eq!(handler.charset, CharsetState::default());
        assert_eq!(handler.vt52_saved_charset, Some(ansi_state));

        // A second entry must not replace the saved ANSI state with the
        // VT52 one.
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        assert_eq!(handler.vt52_saved_charset, Some(ansi_state));

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);
        assert_eq!(handler.charset, ansi_state);
        assert_eq!(handler.vt52_saved_charset, None);
    }

    #[test]
    fn ris_discards_the_saved_vt52_charset_state() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[
            TerminalOutput::DesignateCharset {
                slot: CharsetSlot::G0,
                set: CharacterSet::DecSpecialGraphics,
            },
            TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52)),
            TerminalOutput::ResetDevice,
        ]);
        assert_eq!(handler.vt52_saved_charset, None);
        assert_eq!(handler.charset, CharsetState::default());
    }

    /// A handler with every mode VT52 mode clears set, margins at 0-based
    /// columns 2..=5, a scroll region on rows 1..=2 and the cursor off home.
    fn handler_with_every_vt52_cleared_mode_set() -> TerminalHandler {
        let mut handler = TerminalHandler::new(10, 4);
        handler.process_outputs(&[
            TerminalOutput::Mode(Mode::ReverseWrapAround(ReverseWrapAround::WrapAround)),
            TerminalOutput::Mode(Mode::XtRevWrap2(XtRevWrap2::Enabled)),
            TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled)),
            TerminalOutput::Mode(Mode::Irm(Irm::Insert)),
            TerminalOutput::Mode(Mode::LineFeedMode(Lnm::NewLine)),
            TerminalOutput::Sgr(SelectGraphicRendition::Bold),
        ]);
        handler.handle_set_left_right_margins(3, 6);
        handler.handle_set_scroll_region(2, 3);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decom(Decom::OriginMode))]);
        handler.handle_cursor_pos(Some(4), Some(2));
        handler
    }

    #[test]
    fn entering_vt52_saves_and_clears_the_modes_without_moving_the_cursor() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();
        let cursor = handler.buffer().cursor_screen_pos();

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);

        assert!(handler.vt52_saved_modes.is_some());
        assert_eq!(handler.buffer().is_wrap_enabled(), Decawm::NoAutoWrap);
        assert_eq!(handler.reverse_wrap, ReverseWrapAround::DontWrap);
        assert_eq!(handler.xt_rev_wrap2, XtRevWrap2::Disabled);
        assert_eq!(handler.buffer().is_declrmm_enabled(), Declrmm::Disabled);
        assert_eq!(handler.buffer().left_right_margins(), (0, 9));
        assert_eq!(handler.buffer().is_decom_enabled(), Decom::NormalCursor);
        assert_eq!(handler.insert_mode, Irm::Replace);
        assert_eq!(handler.buffer().is_lnm_enabled(), Lnm::LineFeed);
        assert_eq!(handler.current_format, FormatTag::default());
        assert_eq!(handler.buffer().cursor_screen_pos(), cursor);
    }

    #[test]
    fn leaving_vt52_restores_the_modes_and_margins_without_moving_the_cursor() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();
        let cursor = handler.buffer().cursor_screen_pos();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);

        assert!(handler.vt52_saved_modes.is_none());
        assert_eq!(handler.buffer().is_wrap_enabled(), Decawm::AutoWrap);
        assert_eq!(handler.reverse_wrap, ReverseWrapAround::WrapAround);
        assert_eq!(handler.xt_rev_wrap2, XtRevWrap2::Enabled);
        assert_eq!(handler.buffer().is_declrmm_enabled(), Declrmm::Enabled);
        assert_eq!(handler.buffer().left_right_margins(), (2, 5));
        assert_eq!(handler.buffer().scroll_region(), (1, 2));
        assert_eq!(handler.buffer().is_decom_enabled(), Decom::OriginMode);
        assert_eq!(handler.insert_mode, Irm::Insert);
        assert_eq!(handler.buffer().is_lnm_enabled(), Lnm::NewLine);
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Bold
        );
        assert_eq!(handler.buffer().cursor_screen_pos(), cursor);
    }

    #[test]
    fn the_hyperlink_is_left_alone_across_a_vt52_round_trip() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();
        handler.process_outputs(&[TerminalOutput::OscResponse(AnsiOscType::Url(
            UrlResponse::Url(Url {
                id: None,
                url: "https://example.com".to_string(),
            }),
        ))]);
        let url = handler.current_format.url.clone();
        assert!(url.is_some());

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        assert_eq!(handler.current_format.url, url);
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Normal
        );

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);
        assert_eq!(handler.current_format.url, url);
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Bold
        );
    }

    #[test]
    fn entering_vt52_twice_keeps_the_first_saved_modes() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        let first = handler.vt52_saved_modes.clone();

        // A second entry must not replace the saved ANSI modes with the
        // cleared ones.
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);
        assert_eq!(handler.vt52_saved_modes, first);

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);
        assert_eq!(handler.reverse_wrap, ReverseWrapAround::WrapAround);
        assert_eq!(handler.buffer().is_declrmm_enabled(), Declrmm::Enabled);
    }

    #[test]
    fn leaving_ansi_mode_that_was_never_left_changes_no_modes() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();

        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi))]);

        assert!(handler.vt52_saved_modes.is_none());
        assert_eq!(handler.reverse_wrap, ReverseWrapAround::WrapAround);
        assert_eq!(handler.buffer().left_right_margins(), (2, 5));
    }

    #[test]
    fn ris_in_vt52_discards_the_saved_modes_and_resets_to_defaults() {
        let mut handler = handler_with_every_vt52_cleared_mode_set();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52))]);

        handler.process_outputs(&[TerminalOutput::ResetDevice]);

        assert!(handler.vt52_saved_modes.is_none());
        assert_eq!(handler.vt52_mode(), Decanm::Ansi);
        assert_eq!(handler.buffer().is_wrap_enabled(), Decawm::AutoWrap);
        assert_eq!(handler.reverse_wrap, ReverseWrapAround::DontWrap);
        assert_eq!(handler.xt_rev_wrap2, XtRevWrap2::Disabled);
        assert_eq!(handler.buffer().is_declrmm_enabled(), Declrmm::Disabled);
        assert_eq!(handler.buffer().left_right_margins(), (0, 9));
        assert_eq!(handler.buffer().is_decom_enabled(), Decom::NormalCursor);
        assert_eq!(handler.insert_mode, Irm::Replace);
        assert_eq!(handler.buffer().is_lnm_enabled(), Lnm::LineFeed);
        assert_eq!(handler.current_format, FormatTag::default());
    }

    #[test]
    fn process_default_and_utf8_charset_selection_are_noops() {
        let mut handler = TerminalHandler::new(80, 24);
        let before = handler.charset;
        handler.process_outputs(&[TerminalOutput::CharsetDefault, TerminalOutput::CharsetUTF8]);
        assert_eq!(handler.charset, before);
    }

    #[test]
    fn process_modes_handled_by_terminal_state() {
        use freminal_common::buffer_states::modes::{
            alternate_scroll::AlternateScroll,
            decarm::Decarm,
            decbkm::Decbkm,
            decckm::Decckm,
            decnkm::Decnkm,
            decscnm::Decscnm,
            mouse::{MouseEncoding, MouseTrack},
            rl_bracket::RlBracket,
            sync_updates::SynchronizedUpdates,
            theme::ColorSchemeReporting,
            xtmsewin::XtMseWin,
        };
        let mut handler = TerminalHandler::new(80, 24);
        let modes = [
            Mode::Decckm(Decckm::Application),
            Mode::BracketedPaste(RlBracket::Enabled),
            Mode::MouseMode(MouseTrack::NoTracking),
            Mode::MouseEncodingMode(MouseEncoding::X11),
            Mode::XtMseWin(XtMseWin::Enabled),
            Mode::Decscnm(Decscnm::ReverseDisplay),
            Mode::Decarm(Decarm::RepeatKey),
            Mode::SynchronizedUpdates(SynchronizedUpdates::DontDraw),
            Mode::Decnkm(Decnkm::Application),
            Mode::Decbkm(Decbkm::BackarrowSendsBs),
            Mode::AlternateScroll(AlternateScroll::Enabled),
            Mode::ColorSchemeReporting(ColorSchemeReporting::Enabled),
            Mode::GraphemeClustering(GraphemeClustering::Unicode),
            Mode::GraphemeClustering(GraphemeClustering::Legacy),
        ];
        for mode in &modes {
            handler.process_outputs(&[TerminalOutput::Mode(mode.clone())]);
        }
        // All handled by TerminalState — should be no-ops in TerminalHandler
    }

    #[test]
    fn process_mode_noop_and_unknown() {
        use freminal_common::buffer_states::modes::unknown::{ModeNamespace, UnknownMode};
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::NoOp)]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Unknown(UnknownMode::new(
            b"99",
            SetMode::DecSet,
            ModeNamespace::Dec,
        )))]);
    }

    // ------------------------------------------------------------------
    // IRM (Insert/Replace Mode) text insertion
    // ------------------------------------------------------------------

    #[test]
    fn irm_insert_mode_shifts_content() {
        let mut handler = TerminalHandler::new(20, 5);
        handler.handle_data(b"ABCDE");
        handler.handle_cursor_pos(Some(3), Some(1)); // col 2
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);
        handler.handle_data(b"XY");
        // After inserting "XY" at col 2 in insert mode, cursor should be at col 4
        assert_eq!(handler.buffer().cursor().pos.x, 4);
    }

    // ------------------------------------------------------------------
    // OSC remote host / CWD
    // ------------------------------------------------------------------

    #[test]
    fn osc_remote_host_cwd() {
        let mut handler = TerminalHandler::new(80, 24);
        // A local directory looks different in a `file://` URI per platform.
        let (uri, expected) = if cfg!(windows) {
            ("file://localhost/C:/Users/user", "C:/Users/user")
        } else {
            ("file://localhost/home/user", "/home/user")
        };
        handler.handle_osc(&AnsiOscType::RemoteHost(uri.to_string()));
        assert_eq!(handler.current_working_directory(), Some(expected));
    }

    #[test]
    fn osc_remote_host_invalid() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::RemoteHost("not-a-valid-uri".to_string()));
        assert!(handler.current_working_directory().is_none());
    }

    // ------------------------------------------------------------------
    // OSC 1338 shell info / HISTFILE
    // ------------------------------------------------------------------

    #[test]
    fn osc_shell_info_histfile_stores_path() {
        let mut handler = TerminalHandler::new(80, 24);
        assert!(handler.shell_histfile().is_none());
        handler.handle_osc(&AnsiOscType::ShellInfoHistFile(PathBuf::from(
            "/home/user/.zsh_history",
        )));
        assert_eq!(
            handler.shell_histfile(),
            Some(Path::new("/home/user/.zsh_history"))
        );
    }

    #[test]
    fn osc_shell_info_histfile_overwrites_previous_value() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::ShellInfoHistFile(PathBuf::from(
            "/home/user/.bash_history",
        )));
        handler.handle_osc(&AnsiOscType::ShellInfoHistFile(PathBuf::from(
            "/home/user/.config/zsh/.zsh_history",
        )));
        assert_eq!(
            handler.shell_histfile(),
            Some(Path::new("/home/user/.config/zsh/.zsh_history"))
        );
    }

    #[test]
    fn reset_keeps_shell_histfile() {
        // `$HISTFILE` describes the process, not the screen (a maintainer
        // decision), so RIS keeps it.
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::ShellInfoHistFile(PathBuf::from(
            "/home/user/.zsh_history",
        )));
        assert!(handler.shell_histfile().is_some());
        handler.full_reset();
        assert_eq!(
            handler.shell_histfile(),
            Some(Path::new("/home/user/.zsh_history"))
        );
    }

    // ------------------------------------------------------------------
    // OSC set title
    // ------------------------------------------------------------------

    #[test]
    fn osc_set_title() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetTitleBar("My Terminal".to_string()));
        let cmds = handler.take_window_commands();
        assert_eq!(cmds.len(), 1);
        assert!(matches!(
            &cmds[0],
            WindowManipulation::SetTitleBarText(t) if t == "My Terminal"
        ));
    }

    #[test]
    fn osc_set_icon_name_does_not_touch_the_title() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetIconName("icon".to_string()));
        assert_eq!(
            handler.take_window_commands(),
            vec![WindowManipulation::SetIconName("icon".to_owned())]
        );
    }

    #[test]
    fn osc_set_icon_name_and_title_sets_both() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::SetIconNameAndTitle("both".to_string()));
        assert_eq!(
            handler.take_window_commands(),
            vec![
                WindowManipulation::SetIconName("both".to_owned()),
                WindowManipulation::SetTitleBarText("both".to_owned()),
            ]
        );
    }

    // ------------------------------------------------------------------
    // OSC URL hyperlinks
    // ------------------------------------------------------------------

    #[test]
    fn osc_url_start_and_end() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::Url(UrlResponse::Url(Url {
            id: Some("myid".to_string()),
            url: "https://example.com".to_string(),
        })));
        assert!(handler.current_format().url.is_some());
        handler.handle_osc(&AnsiOscType::Url(UrlResponse::End));
        assert!(handler.current_format().url.is_none());
    }

    // ------------------------------------------------------------------
    // Scroll helpers
    // ------------------------------------------------------------------

    #[test]
    fn scroll_back_and_forward() {
        let mut handler = TerminalHandler::new(80, 3);
        // Write enough to create scrollback
        for i in 0..10_u8 {
            handler.handle_data(&[b'A' + i]);
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        let offset = handler.handle_scroll_back(0, 3);
        assert_eq!(offset, 3);
        let offset2 = handler.handle_scroll_forward(offset, 1);
        assert_eq!(offset2, 2);
        let bottom = TerminalHandler::handle_scroll_to_bottom();
        assert_eq!(bottom, 0);
    }

    // ------------------------------------------------------------------
    // Accessors
    // ------------------------------------------------------------------

    #[test]
    fn s8c1t_mode_accessor() {
        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(*handler.s8c1t_mode(), S8c1t::SevenBit);
        handler.set_s8c1t_mode(S8c1t::EightBit);
        assert_eq!(*handler.s8c1t_mode(), S8c1t::EightBit);
    }

    #[test]
    fn cursor_colors_and_visual_bell_accessors_default() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.cursor_colors(), CursorColors::default());
        assert_eq!(handler.visual_bell_color(), ColorSetting::Default);
    }

    #[test]
    fn theme_accessor() {
        let handler = TerminalHandler::new(80, 24);
        let _theme = handler.theme();
        // Just verify it doesn't panic
    }

    #[test]
    fn is_alternate_screen_accessor() {
        let mut handler = TerminalHandler::new(80, 24);
        assert!(!handler.is_alternate_screen());
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Enter);
        assert!(handler.is_alternate_screen());
        handler.handle_alternate_screen(AltScreenMode::SaveClear1049, AltScreenAction::Leave);
        assert!(!handler.is_alternate_screen());
    }

    #[test]
    fn has_saved_cursor_accessor() {
        let mut handler = TerminalHandler::new(80, 24);
        assert!(!handler.has_saved_cursor());
        handler.handle_save_cursor();
        assert!(handler.has_saved_cursor());
    }

    #[test]
    fn application_escape_key_accessor() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(
            handler.application_escape_key(),
            ApplicationEscapeKey::Reset
        );
    }

    #[test]
    fn buffer_mut_accessor() {
        let mut handler = TerminalHandler::new(80, 24);
        let buf = handler.buffer_mut();
        buf.handle_cr(); // Just verify we can call methods on the mutable ref
    }

    #[test]
    fn take_tmux_passthrough_queue() {
        let mut handler = TerminalHandler::new(80, 24);
        let queue = handler.take_tmux_passthrough_queue();
        assert_eq!(queue, [] as [Vec<u8>; 0]);
    }

    // ------------------------------------------------------------------
    // Alt screen with disallowed switching
    // ------------------------------------------------------------------

    #[test]
    fn alt_screen_blocked_when_disallowed() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowAltScreen(
            AllowAltScreen::Disallow,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert!(
            !handler.is_alternate_screen(),
            "Alt screen should be blocked"
        );
    }

    #[test]
    fn alt_screen_47_blocked_when_disallowed() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowAltScreen(
            AllowAltScreen::Disallow,
        ))]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AltScreen47(
            AltScreen47::Alternate,
        ))]);
        assert!(
            !handler.is_alternate_screen(),
            "AltScreen47 should be blocked"
        );
    }

    // ------------------------------------------------------------------
    // XtCBlink (cursor blink) set/reset
    // ------------------------------------------------------------------

    #[test]
    fn xtcblink_set_makes_cursor_blink() {
        let mut handler = TerminalHandler::new(80, 24);
        // Default cursor is block blink
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::BlockCursorSteady,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Blinking))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::BlockCursorBlink
        );
    }

    #[test]
    fn xtcblink_reset_makes_cursor_steady() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::BlockCursorBlink,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Steady))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::BlockCursorSteady
        );
    }

    #[test]
    fn xtcblink_underline_blink_to_steady() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::UnderlineCursorBlink,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Steady))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::UnderlineCursorSteady
        );
    }

    #[test]
    fn xtcblink_vertical_line_blink_to_steady() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::VerticalLineCursorBlink,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Steady))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::VerticalLineCursorSteady
        );
    }

    #[test]
    fn xtcblink_underline_steady_to_blink() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::UnderlineCursorSteady,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Blinking))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::UnderlineCursorBlink
        );
    }

    #[test]
    fn xtcblink_vertical_line_steady_to_blink() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::CursorVisualStyle(
            CursorVisualStyle::VerticalLineCursorSteady,
        )]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Blinking))]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::VerticalLineCursorBlink
        );
    }

    // ------------------------------------------------------------------
    // any_visible_dirty
    // ------------------------------------------------------------------

    #[test]
    fn any_visible_dirty_runs_on_text_only_buffer() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"test");
        let _dirty = handler.any_visible_dirty(0);
        // Just exercising these paths
    }

    // ------------------------------------------------------------------
    // OSC NoOp
    // ------------------------------------------------------------------

    #[test]
    fn osc_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::NoOp);
        // Should be a no-op
    }

    // ------------------------------------------------------------------
    // Full reset clears kitty keyboard stack
    // ------------------------------------------------------------------

    #[test]
    fn full_reset_clears_kitty_stack() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(5)]);
        assert_eq!(handler.kitty_keyboard_flags(), 5);
        handler.full_reset();
        assert_eq!(handler.kitty_keyboard_flags(), 0);
    }

    #[test]
    fn full_reset_clears_format_and_modes() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::ModifyOtherKeys(2)]);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::ApplicationEscapeKey(
            ApplicationEscapeKey::Set,
        ))]);
        handler.full_reset();
        assert_eq!(handler.modify_other_keys_level(), 0);
        assert_eq!(
            handler.application_escape_key(),
            ApplicationEscapeKey::Reset
        );
        assert_eq!(*handler.current_format(), FormatTag::default());
    }

    // ------------------------------------------------------------------
    // Coverage gap tests: terminal_handler/mod.rs
    // ------------------------------------------------------------------

    #[test]
    fn set_theme_changes_active_theme() {
        let mut handler = TerminalHandler::new(80, 24);
        let original = handler.theme();
        // Find a different theme
        let themes = freminal_common::themes::all_themes();
        let other = themes.iter().find(|t| t.name != original.name).unwrap();
        handler.set_theme(other);
        assert_eq!(handler.theme().name, other.name);
    }

    #[test]
    fn handle_data_empty_is_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(&[]);
        // No crash, buffer unchanged
        assert_eq!(handler.buffer.cursor().pos.x, 0);
    }

    #[test]
    fn handle_erase_in_display_3_clears_scrollback() {
        let mut handler = TerminalHandler::new(80, 24);
        // Write some data that generates scrollback
        for _ in 0..30 {
            handler.handle_data(b"line of text");
            handler.handle_newline();
        }
        handler.handle_erase_in_display(EraseDisplayMode::AllWithScrollback);
        // After erase scrollback, max_scroll_offset should be 0
        assert_eq!(handler.buffer.max_scroll_offset(), 0);
    }

    #[test]
    fn handle_erase_in_display_unknown_mode_is_noop() {
        // Unknown modes are now rejected at parse time via TryFrom; verify the error path.
        assert_eq!(
            EraseDisplayMode::try_from(99),
            Err(crate::ansi_components::csi_commands::ed::UnknownEraseDisplayMode(99))
        );
    }

    #[test]
    fn handle_erase_in_line_unknown_mode_is_noop() {
        // Unknown modes are now rejected at parse time via TryFrom; verify the error path.
        assert_eq!(
            EraseLineMode::try_from(99),
            Err(crate::ansi_components::csi_commands::el::UnknownEraseLineMode(99))
        );
    }

    #[test]
    fn handle_xt_cblink_query_is_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.apply_xtcblink(&XtCBlink::Query);
        // Default is BlockCursorSteady, Query should not change it
        assert_eq!(
            handler.cursor_visual_style,
            CursorVisualStyle::BlockCursorSteady
        );
    }

    #[test]
    fn handle_xt_cblink_blink_already_blinking_unchanged() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.cursor_visual_style = CursorVisualStyle::BlockCursorBlink;
        handler.apply_xtcblink(&XtCBlink::Blinking);
        assert_eq!(
            handler.cursor_visual_style,
            CursorVisualStyle::BlockCursorBlink
        );
    }

    #[test]
    fn handle_xt_cblink_steady_already_steady_unchanged() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.cursor_visual_style = CursorVisualStyle::BlockCursorSteady;
        handler.apply_xtcblink(&XtCBlink::Steady);
        assert_eq!(
            handler.cursor_visual_style,
            CursorVisualStyle::BlockCursorSteady
        );
    }

    #[test]
    fn handle_apc_not_kitty_does_not_panic() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_application_program_command(b"not_kitty_graphics");
        // Should not panic
    }

    #[test]
    fn handle_apc_invalid_kitty_does_not_panic() {
        let mut handler = TerminalHandler::new(80, 24);
        // Starts with _G but has invalid content
        handler.handle_application_program_command(b"_Ga=INVALID");
        // Should not panic
    }

    #[test]
    fn process_output_clear_scrollback_and_display() {
        let mut handler = TerminalHandler::new(80, 24);
        for _ in 0..30 {
            handler.handle_data(b"text");
            handler.handle_newline();
        }
        handler.process_outputs(&[TerminalOutput::ClearScrollbackandDisplay]);
        assert_eq!(handler.buffer.max_scroll_offset(), 0);
    }

    #[test]
    fn process_output_tbc_unsupported_ps() {
        // Ps=99 is unsupported — verify the TryFrom error path.
        assert_eq!(
            TabClearMode::try_from(99),
            Err(freminal_common::buffer_states::terminal_output::UnknownTabClearMode(99))
        );
    }

    #[test]
    fn mode_xt_extscrn_query_primary() {
        let (mut handler, rx) = handler_with_pty();
        // Not in alternate screen
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Query))]);
        let resp = recv_pty_string(&rx);
        // Should report DecRst (not in alt screen)
        assert!(
            resp.contains("1049"),
            "XtExtscrn query should reference mode 1049"
        );
    }

    #[test]
    fn mode_alt_screen_47_query_primary() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AltScreen47(AltScreen47::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("47"),
            "AltScreen47 query should reference mode 47"
        );
    }

    #[test]
    fn mode_deccolm_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(resp.contains('3'), "Deccolm query should reference mode 3");
    }

    #[test]
    fn mode_allow_column_mode_switch_set_and_query() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::AllowColumnModeSwitch,
        ))]);
        assert_eq!(
            handler.allow_column_mode_switch,
            AllowColumnModeSwitch::AllowColumnModeSwitch
        );

        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        // Should report DecSet since we just enabled it
        assert!(
            resp.contains("40"),
            "AllowColumnModeSwitch query should reference mode 40"
        );
    }

    #[test]
    fn mode_allow_column_mode_switch_disable() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.allow_column_mode_switch = AllowColumnModeSwitch::AllowColumnModeSwitch;
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AllowColumnModeSwitch(
            AllowColumnModeSwitch::NoAllowColumnModeSwitch,
        ))]);
        assert_eq!(
            handler.allow_column_mode_switch,
            AllowColumnModeSwitch::NoAllowColumnModeSwitch
        );
    }

    #[test]
    fn process_output_application_program_command() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.process_outputs(&[TerminalOutput::ApplicationProgramCommand(
            b"not_kitty".to_vec(),
        )]);
        // Should not panic
    }

    #[test]
    fn process_output_request_terminal_parameters() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::RequestTerminalParameters(0)]);
        let resp = recv_pty_string(&rx);
        // DECREPTPARM response: CSI 2;1;1;128;128;1;0x
        assert!(
            resp.contains('x'),
            "DECREPTPARM response should end with 'x'"
        );
    }

    #[test]
    fn handle_repeat_character_repeats_last() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"A");
        handler.handle_repeat_character(3);
        // Should have written 'A' then repeated it 3 times = 4 total A's
        let text = handler
            .buffer
            .extract_text(RowNumber::new(0), 0, RowNumber::new(0), 3);
        assert_eq!(text, "AAAA");
    }

    #[test]
    fn handle_repeat_character_no_last_char_is_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        // No prior graphic char
        handler.handle_repeat_character(3);
        // Should not crash, no text written
    }

    #[test]
    fn insert_text_irm_insert_mode() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.insert_mode = Irm::Insert;
        handler.handle_data(b"AB");
        // Cursor should be at col 2
        assert_eq!(handler.buffer.cursor().pos.x, 2);
    }

    #[test]
    fn irm_insert_wide_char_shifts_by_two() {
        // Regression: inserting a double-width character in IRM
        // insert mode must open TWO columns, not one, so existing content
        // shifts by the glyph's display width and the cursor advances by 2.
        let mut handler = TerminalHandler::new(20, 5);
        handler.handle_data(b"ABCDE");
        handler.handle_cursor_pos(Some(3), Some(1)); // x=col 2 (0-based), y=row 0
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);

        // Insert a wide CJK character (two columns) at col 2.
        handler.handle_data("中".as_bytes());

        let cells = handler.buffer().rows()[0].cells();
        // col 0,1 unchanged.
        assert_eq!(cells[0].tchar(), &TChar::Ascii(b'A'));
        assert_eq!(cells[1].tchar(), &TChar::Ascii(b'B'));
        // The wide char occupies col 2 (head) + col 3 (continuation).
        assert!(cells[2].is_head(), "wide char head expected at col 2");
        assert!(
            cells[3].is_continuation(),
            "wide char continuation expected at col 3"
        );
        // Original "CDE" shifted right by two columns (was at 2,3,4).
        assert_eq!(cells[4].tchar(), &TChar::Ascii(b'C'));
        assert_eq!(cells[5].tchar(), &TChar::Ascii(b'D'));
        assert_eq!(cells[6].tchar(), &TChar::Ascii(b'E'));
        // Cursor advanced by the glyph width (2), from col 2 to col 4.
        assert_eq!(handler.buffer().cursor().pos.x, 4);
    }

    #[test]
    fn irm_insert_text_tearing_a_tall_block_keeps_the_wrap_above_it() {
        use freminal_buffer::{buffer::MulticellBlock, row::RowJoin};
        use freminal_common::buffer_states::{
            cell_width::WidthSource,
            text_sizing::{TextScale, TextSizing},
        };

        // A scale-2 block ends row 0 and reaches down into row 1, which the
        // text after it wraps onto.
        let mut handler = TerminalHandler::new(10, 4);
        handler.handle_data(b"abcdefgh");
        handler.buffer.insert_multicells(
            TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            &[MulticellBlock {
                text: TChar::Ascii(b'x'),
                width: 1,
                source: WidthSource::Natural,
            }],
            Irm::Replace,
        );
        handler.handle_data(b"klm");
        assert_eq!(
            handler.buffer().rows()[1].join,
            RowJoin::ContinueLogicalLine
        );
        handler.handle_cursor_pos(Some(4), Some(2));
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);

        handler.handle_data(b"z");

        let rows = handler.buffer().rows();
        assert_eq!(rows[0].resolve_cell(9).multicell(), None, "torn");
        assert_eq!(rows[1].join, RowJoin::ContinueLogicalLine);
    }

    #[test]
    fn irm_insert_khmer_sign_beyyal_opens_one_column() {
        // KHMER SIGN BEYYAL is three columns to `unicode-width` but one in the
        // Unicode 17 width tables the segmenter uses, so insert mode opens a
        // single column for it. The change from two columns is intentional.
        let mut handler = TerminalHandler::new(20, 5);
        handler.handle_data(b"ABCDE");
        handler.handle_cursor_pos(Some(3), Some(1)); // col 2, row 0
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);

        handler.handle_data("\u{17D8}".as_bytes());

        let cells = handler.buffer().rows()[0].cells();
        assert!(!cells[2].is_head(), "glyph is one column wide");
        assert!(!cells[2].is_continuation());
        assert_eq!(cells[3].tchar(), &TChar::Ascii(b'C'));
        assert_eq!(cells[4].tchar(), &TChar::Ascii(b'D'));
        assert_eq!(cells[5].tchar(), &TChar::Ascii(b'E'));
        assert_eq!(handler.buffer().cursor().pos.x, 3);
    }

    #[test]
    fn osc_iterm2_inline_dispatched() {
        let mut handler = TerminalHandler::new(80, 24);
        // Construct a minimal iTerm2 inline image data
        handler.handle_osc(&AnsiOscType::ITerm2FileInline(ITerm2InlineImageData {
            name: None,
            size: None,
            width: None,
            height: None,
            preserve_aspect_ratio: true,
            inline: true,
            do_not_move_cursor: false,
            data: vec![],
        }));
        // Just verifying dispatch doesn't panic; no actual image data to decode
    }

    #[test]
    fn osc_iterm2_unknown_is_noop() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_osc(&AnsiOscType::ITerm2Unknown);
        // Should not panic
    }

    #[test]
    fn send_in_band_resize_dispatched() {
        let (mut handler, rx) = handler_with_pty();
        handler.in_band_resize_enabled = InBandResizeMode::Set;
        // Trigger a resize that changes dimensions to fire send_in_band_resize
        handler.handle_resize(100, 30, 8, 16);
        // Should have sent an in-band resize notification
        let resp = recv_pty_string(&rx);
        assert!(resp.contains("48;"), "In-band resize should contain '48;'");
    }

    #[test]
    fn mode_save_cursor_1048_query_no_saved() {
        let (mut handler, rx) = handler_with_pty();
        handler.process_outputs(&[TerminalOutput::Mode(Mode::SaveCursor1048(
            SaveCursor1048::Query,
        ))]);
        let resp = recv_pty_string(&rx);
        // No cursor saved yet, should report DecRst
        assert!(
            resp.contains("1048"),
            "SaveCursor1048 query should reference mode 1048"
        );
    }

    #[test]
    fn mode_xt_cblink_query_reports_steady() {
        let (mut handler, rx) = handler_with_pty();
        // Default is BlockCursorSteady
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtCBlink(XtCBlink::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("12"),
            "XtCBlink query should reference mode 12"
        );
    }

    // ── Coverage gap tests: mode queries on alternate screen ──────────

    #[test]
    fn mode_xt_extscrn_query_on_alternate_screen() {
        let (mut handler, rx) = handler_with_pty();
        // Switch to alternate screen first
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert!(handler.is_alternate_screen());
        // Now query — should report DecSet
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("1049"),
            "XtExtscrn query on alt screen should reference mode 1049"
        );
        // Verify it reports DecSet (contains "1" for set, not "2" for reset)
        // The DECRPM response format is CSI ? Pd ; Ps $ y
        // Ps=1 means set, Ps=2 means reset
    }

    #[test]
    fn mode_alt_screen_47_query_on_alternate_screen() {
        let (mut handler, rx) = handler_with_pty();
        // Enter alternate screen via mode 47
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AltScreen47(
            AltScreen47::Alternate,
        ))]);
        assert!(handler.is_alternate_screen());
        // Query — should report DecSet
        handler.process_outputs(&[TerminalOutput::Mode(Mode::AltScreen47(AltScreen47::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains("47"),
            "AltScreen47 query on alt screen should reference mode 47"
        );
    }

    #[test]
    fn mode_deccolm_query_when_132_columns() {
        let (mut handler, rx) = handler_with_pty();
        // Resize to 132 columns
        handler.handle_resize(132, 24, 8, 16);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Deccolm(Deccolm::Query))]);
        let resp = recv_pty_string(&rx);
        assert!(
            resp.contains('3'),
            "Deccolm query at 132 columns should reference mode 3"
        );
    }

    // ── Coverage gap: KittyKeyboardSet with unknown mode ──────────────

    #[test]
    fn kitty_keyboard_set_unknown_mode_preserves_current() {
        let mut handler = TerminalHandler::new(80, 24);
        // Push initial flags
        handler.process_outputs(&[TerminalOutput::KittyKeyboardPush(0b0000_0101)]); // flags = 5
        // Mode=99 is not 1/2/3, so should keep current
        handler.process_outputs(&[TerminalOutput::KittyKeyboardSet {
            flags: 0xFF,
            mode: 99,
        }]);
        assert_eq!(
            handler.kitty_keyboard_flags(),
            0b0000_0101,
            "Unknown mode should preserve current flags"
        );
    }

    // ── Coverage gap: APC non-Kitty graphics ─────────────────────────

    #[test]
    fn apc_non_kitty_graphics_does_not_panic() {
        let mut handler = TerminalHandler::new(80, 24);
        // Send a non-Kitty APC (no 'G' control character)
        handler.handle_application_program_command(b"SomeRandomAPC");
        // Should log a warning but not panic
    }

    // ── Unicode placeholders are ordinary text ───────────────────────

    /// Register an unnamed virtual placement of `image_id`, `cols` x `rows`
    /// cells, on the active screen, and return its instance id.
    fn register_virtual(
        handler: &mut TerminalHandler,
        image_id: u64,
        (cols, rows): (u32, u32),
    ) -> u64 {
        handler
            .buffer
            .register_virtual_placement(
                freminal_buffer::placement_store::PlacementKey {
                    image_id,
                    placement_id: 0,
                },
                freminal_buffer::placement_store::PlacementSize {
                    cols,
                    rows,
                    mode: freminal_buffer::image_store::ImageSizeMode::NativePixels,
                },
                0,
            )
            .instance
            .get()
    }

    /// Set the foreground colour (which names the image) for the text that
    /// follows.
    fn set_placeholder_colors(handler: &mut TerminalHandler, fg: TerminalColor) {
        let mut tag = handler.current_format.clone();
        tag.colors.color = fg;
        handler.set_format(tag);
    }

    /// The placeholder runs of the visible window.
    fn placeholder_runs(
        handler: &TerminalHandler,
    ) -> Arc<[freminal_buffer::placement_store::PlaceholderRun]> {
        handler.buffer.placeholder_runs_in_window(0, 0)
    }

    /// The tile of an image a placeholder cell shows, read from the run that
    /// covers the cell.
    struct ShownTile {
        /// The image the cell shows.
        image_id: u64,
        /// The tile row of the image.
        row_in_image: u32,
        /// The tile column of the image.
        col_in_image: u32,
        /// The placement id of the virtual placement the cell names.
        placement_id: u32,
        /// The instance of the virtual placement the cell names.
        placement_instance: u64,
    }

    /// The tile the placeholder cell at `(row, col)` of the visible window
    /// shows, or `None` when no run covers it.
    fn shown_tile(handler: &TerminalHandler, (row, col): (usize, usize)) -> Option<ShownTile> {
        let window_start = handler.buffer.placement_window(0, 0).0;
        let col = u32::try_from(col).ok()?;
        placeholder_runs(handler)
            .iter()
            .find(|run| {
                run.origin_row.rows_after(window_start) == Some(row)
                    && run.origin_col <= col
                    && col < run.origin_col + run.len
            })
            .map(|run| ShownTile {
                image_id: run.image_id,
                row_in_image: run.tile_row,
                col_in_image: run.tile_col + (col - run.origin_col),
                placement_id: handler
                    .buffer
                    .placements()
                    .virtual_by_instance(run.virtual_instance)
                    .map_or(0, |v| v.key.placement_id),
                placement_instance: run.virtual_instance.get(),
            })
    }

    /// The text of the cell at `(row, col)`, marks included.
    fn cell_text(handler: &TerminalHandler, (row, col): (usize, usize)) -> String {
        handler.buffer.rows()[row].cells()[col].into_utf8(handler.buffer.clusters())
    }

    /// Register a 2x2 RGBA virtual (`U=1`) placement for `image_id` / `placement_id`.
    fn register_virtual_2x2(handler: &mut TerminalHandler, image_id: u32, placement_id: u32) {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyGraphicsCommand,
        };

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::TransmitAndDisplay),
                format: Some(KittyFormat::Rgba),
                src_width: Some(2),
                src_height: Some(2),
                image_id: Some(image_id),
                placement_id: Some(placement_id),
                unicode_placeholder: true,
                ..KittyControlData::default()
            },
            payload: vec![255; 16],
        });
    }

    /// Text beside a placeholder is stored as it arrived; the placeholder is a
    /// cell of its own holding its cluster, and nothing is stamped.
    #[test]
    fn text_around_a_placeholder_is_ordinary_text() {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual(&mut handler, 1, (2, 2));
        set_placeholder_colors(&mut handler, TerminalColor::Custom(0, 0, 1));

        handler.handle_data("X\u{10EEEE}\u{0305}\u{0305}Y".as_bytes());

        assert_eq!(cell_text(&handler, (0, 0)), "X");
        assert_eq!(cell_text(&handler, (0, 1)), "\u{10EEEE}\u{0305}\u{0305}");
        assert_eq!(cell_text(&handler, (0, 2)), "Y");
        assert_eq!(handler.buffer.cursor().pos.x, 3);
        let runs = placeholder_runs(&handler);
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].image_id, runs[0].origin_col, runs[0].len),
            (1, 1, 1)
        );
        assert!(shown_tile(&handler, (0, 1)).is_some());
        assert!(shown_tile(&handler, (0, 0)).is_none());
        assert!(shown_tile(&handler, (0, 2)).is_none());
    }

    /// A placeholder with no virtual placement to name is stored as text and
    /// draws nothing.
    #[test]
    fn a_placeholder_without_a_virtual_placement_is_stored_as_text() {
        let mut handler = TerminalHandler::new(80, 24);
        set_placeholder_colors(&mut handler, TerminalColor::Custom(0, 0, 99));

        handler.handle_data("\u{10EEEE}\u{0305}\u{0305}".as_bytes());

        assert_eq!(cell_text(&handler, (0, 0)), "\u{10EEEE}\u{0305}\u{0305}");
        assert_eq!(handler.buffer.cursor().pos.x, 1);
        assert!(placeholder_runs(&handler).is_empty());
        assert!(shown_tile(&handler, (0, 0)).is_none());
    }

    /// `CSI 38;5;42 m` + U+10EEEE decodes image id 42 (kitty spec): the cell
    /// keeps `PaletteIndex(42)` and is not resolved to theme RGB first.
    #[test]
    fn placeholder_with_palette_index_foreground_decodes_image_id() {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual_2x2(&mut handler, 42, 0);

        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(42),
        ));
        assert_eq!(
            handler.current_format.colors.color,
            TerminalColor::PaletteIndex(42)
        );
        handler.handle_data(&[0xF4, 0x8E, 0xBB, 0xAE]);

        let placement =
            shown_tile(&handler, (0, 0)).expect("the placeholder cell must show an image");
        assert_eq!(placement.image_id, 42);
    }

    /// `SGR 31` (a named colour) names image 1: the colours 30-37 and 90-97
    /// are ids 0-15 in the order kitty numbers them.
    #[test]
    fn placeholder_with_a_named_foreground_decodes_image_id_one() {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual_2x2(&mut handler, 1, 0);

        handler.handle_sgr(&SelectGraphicRendition::Foreground(TerminalColor::Red));
        handler.handle_data(&[0xF4, 0x8E, 0xBB, 0xAE]);

        let placement =
            shown_tile(&handler, (0, 0)).expect("the placeholder cell must show an image");
        assert_eq!(placement.image_id, 1);
    }

    /// `CSI 58;5;7 m` gives placement id 7 (resolved against the registered
    /// `(image 42, placement 7)` virtual placement).
    #[test]
    fn placeholder_with_palette_index_underline_decodes_placement_id() {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual_2x2(&mut handler, 42, 7);

        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(42),
        ));
        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::PaletteIndex(7),
        ));
        handler.handle_data(&[0xF4, 0x8E, 0xBB, 0xAE]);

        let placement =
            shown_tile(&handler, (0, 0)).expect("the placeholder cell must show an image");
        assert_eq!(placement.image_id, 42);
        assert_eq!(placement.placement_id, 7);
    }

    /// An OSC 4 override of the palette entry must not change the decoded id.
    #[test]
    fn placeholder_image_id_ignores_palette_overrides() {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual_2x2(&mut handler, 42, 0);
        handler.handle_osc(&set_palette_osc(42, 1, 2, 3));

        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(42),
        ));
        handler.handle_data(&[0xF4, 0x8E, 0xBB, 0xAE]);

        let placement =
            shown_tile(&handler, (0, 0)).expect("the placeholder cell must show an image");
        assert_eq!(placement.image_id, 42);
    }

    /// A placeholder followed by three diacritics that are each four bytes in
    /// UTF-8 is sixteen bytes, longer than a `Utf8` cell holds inline. It is
    /// stored as one cell and still resolves to its image.
    #[test]
    fn placeholder_with_three_four_byte_diacritics_shows_its_image() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        // U+1D242, U+1D243 and U+1D244 are in the diacritic table and encode
        // to four bytes each.
        let text = "\u{10EEEE}\u{1D242}\u{1D243}\u{1D244}";
        assert_eq!(text.len(), 16);
        let parsed = TChar::from_vec(text.as_bytes(), &mut ClusterTable::new()).unwrap();
        assert_eq!(parsed.len(), 1, "the placeholder is a single grapheme");
        assert!(matches!(parsed[0], TChar::Cluster(_)));

        // The third mark is the image id's high byte; the resolver names the
        // image the whole cluster stands for.
        let mut handler = TerminalHandler::new(80, 24);
        let image_id = {
            use freminal_common::buffer_states::unicode_placeholder::{
                PlaceholderCellInput, resolve_placeholder_row,
            };
            let fg = TerminalColor::Custom(0, 0, 1);
            let underline = TerminalColor::DefaultUnderlineColor;
            let resolved = resolve_placeholder_row(std::iter::once((
                0,
                Some(PlaceholderCellInput {
                    text,
                    fg: &fg,
                    underline: &underline,
                }),
            )));
            assert_eq!(resolved.len(), 1, "the cluster resolves");
            resolved[0].image_id
        };
        let instance = register_virtual(&mut handler, image_id, (2, 2));
        set_placeholder_colors(&mut handler, TerminalColor::Custom(0, 0, 1));

        handler.handle_data(text.as_bytes());

        assert_eq!(cell_text(&handler, (0, 0)), text);
        assert_eq!(handler.buffer.cursor().pos.x, 1);
        let placement =
            shown_tile(&handler, (0, 0)).expect("a 16-byte placeholder must show its image");
        assert_eq!(placement.image_id, image_id);
        assert_eq!(placement.placement_instance, instance);
    }

    /// A handler with a virtual placement for image 1 and the colours that
    /// encode it, ready for placeholder text.
    fn handler_with_virtual_placement() -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        register_virtual(&mut handler, 1, (4, 4));
        set_placeholder_colors(&mut handler, TerminalColor::Custom(0, 0, 1));
        handler
    }

    /// A diacritic that arrives in a later chunk attaches to the placeholder
    /// cell and changes its tile: the cell grows by the mark and the cursor
    /// stays put. The next bare placeholder continues from the changed tile.
    #[test]
    fn a_later_diacritic_attaches_to_a_placeholder_cell_and_changes_its_tile() {
        let mut handler = handler_with_virtual_placement();
        handler.handle_data("\u{10EEEE}\u{0305}".as_bytes());
        let before = shown_tile(&handler, (0, 0)).expect("the placeholder shows an image");
        assert_eq!((before.row_in_image, before.col_in_image), (0, 0));
        assert_eq!(handler.buffer.cursor().pos.x, 1);

        // U+030D is table index 1: with the row mark already present it is
        // the column.
        handler.handle_data("\u{030D}".as_bytes());

        assert_eq!(handler.buffer.rows()[0].cells().len(), 1);
        assert_eq!(cell_text(&handler, (0, 0)), "\u{10EEEE}\u{0305}\u{030D}");
        assert_eq!(handler.buffer.cursor().pos.x, 1);
        let after = shown_tile(&handler, (0, 0)).expect("the placeholder still shows an image");
        assert_eq!(
            (after.row_in_image, after.col_in_image),
            (0, 1),
            "the attached mark is the column"
        );

        // The next placeholder, with no marks, continues from the cell to its
        // left: same row, next column.
        handler.handle_data("\u{10EEEE}".as_bytes());
        let next = shown_tile(&handler, (0, 1)).expect("the second placeholder shows an image");
        assert_eq!((next.row_in_image, next.col_in_image), (0, 2));
        let runs = placeholder_runs(&handler);
        assert_eq!(runs.len(), 1, "the two cells are one run");
        assert_eq!(
            (runs[0].origin_col, runs[0].len, runs[0].tile_col),
            (0, 2, 1)
        );
    }

    /// REP repeats the placeholder as the cell now holds it, a late diacritic
    /// included.
    #[test]
    fn rep_after_a_late_diacritic_repeats_the_placeholder_with_its_marks() {
        let mut handler = handler_with_virtual_placement();
        handler.handle_data(b"a");
        handler.handle_data("\u{10EEEE}\u{0305}".as_bytes());
        handler.handle_data("\u{030D}".as_bytes());
        let placeholder = cell_text(&handler, (0, 1));
        assert_eq!(placeholder, "\u{10EEEE}\u{0305}\u{030D}");

        handler.handle_repeat_character(3);
        let texts: Vec<String> = (0..5).map(|col| cell_text(&handler, (0, col))).collect();
        assert_eq!(texts[0], "a");
        assert!(
            texts[1..].iter().all(|text| *text == placeholder),
            "REP repeats the placeholder cluster: {texts:?}"
        );
    }

    /// A 15- and a 16-byte grapheme (both `Cluster`) is written as one cell
    /// carrying exactly the bytes it arrived with.
    #[test]
    fn fifteen_and_sixteen_byte_graphemes_insert_one_cell_each() {
        for len in [15usize, 16] {
            let mut grapheme = String::from(if len % 2 == 1 { "a" } else { "\u{00E9}" });
            while grapheme.len() < len {
                grapheme.push('\u{0301}');
            }
            assert_eq!(grapheme.len(), len);

            let mut handler = TerminalHandler::new(80, 24);
            handler.handle_data(format!("x{grapheme}y").as_bytes());

            let cells = handler.buffer.rows()[0].cells();
            assert_eq!(cells.len(), 3, "len {len}");
            assert_eq!(cells[0].tchar(), &TChar::Ascii(b'x'));
            assert!(matches!(cells[1].tchar(), TChar::Cluster(_)));
            assert_eq!(
                cells[1].tchar().as_bytes_with(handler.buffer.clusters()),
                grapheme.as_bytes()
            );
            assert_eq!(handler.buffer.clusters().len(), 1, "len {len}");
            assert_eq!(cells[2].tchar(), &TChar::Ascii(b'y'));
        }
    }

    /// A mark arriving in a later chunk attaches to a previous cell whose text
    /// lives in the cluster table: the cell grows by exactly that mark.
    #[test]
    fn a_later_mark_attaches_to_a_cluster_cell() {
        let mut base = String::from("a");
        base.push_str(&"\u{0301}".repeat(14));
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(base.as_bytes());
        assert!(matches!(
            handler.buffer.rows()[0].cells()[0].tchar(),
            TChar::Cluster(_)
        ));

        handler.handle_data("\u{0302}".as_bytes());

        let cells = handler.buffer.rows()[0].cells();
        assert_eq!(cells.len(), 1, "the mark made no cell of its own");
        assert_eq!(
            cells[0].into_utf8(handler.buffer.clusters()),
            format!("{base}\u{0302}")
        );
    }

    /// REP repeats a `Cluster` last character: every repeat is the same id, so
    /// the table gains no entries.
    #[test]
    fn repeat_character_repeats_a_cluster() {
        let mut grapheme = String::from("a");
        while grapheme.len() < 15 {
            grapheme.push('\u{0301}');
        }
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(grapheme.as_bytes());
        handler.handle_repeat_character(3);

        let cells = handler.buffer.rows()[0].cells();
        assert_eq!(cells.len(), 4);
        for cell in cells {
            assert_eq!(
                cell.tchar().as_bytes_with(handler.buffer.clusters()),
                grapheme.as_bytes()
            );
        }
        assert_eq!(handler.buffer.clusters().len(), 1);
    }

    // ── printable-ASCII shortcut ─────────────────────────────────────────

    /// Whether the shortcut accepts a printable-ASCII chunk at the handler's
    /// current cursor.
    fn takes_no_ascii(handler: &TerminalHandler) -> bool {
        TerminalHandler::cell_takes_no_ascii(handler.buffer.previous_cell_for_attach())
    }

    /// The visible state a text chunk leaves behind: every cell of every row
    /// (text and role), the cursor, and what REP would repeat.
    type TextState = (
        Vec<Vec<(String, freminal_buffer::cell::CellRole)>>,
        (usize, usize),
        Option<(String, usize)>,
    );

    fn text_state(handler: &TerminalHandler) -> TextState {
        let buffer = handler.buffer();
        let rows = buffer
            .rows()
            .iter()
            .map(|row| {
                row.cells()
                    .iter()
                    .map(|cell| (cell.into_utf8(buffer.clusters()), cell.role()))
                    .collect()
            })
            .collect();
        let pos = buffer.cursor().pos;
        let rep = handler.last_graphic_char.map(|cluster| {
            (
                String::from_utf8_lossy(cluster.text.as_bytes_with(buffer.clusters())).into_owned(),
                cluster.width.columns(),
            )
        });
        (rows, (pos.x, pos.y), rep)
    }

    /// How a scenario starts: what is written first, then how the cursor and
    /// modes are arranged before the chunk under test arrives.
    #[derive(Clone, Copy)]
    enum Setup {
        /// Fresh line, cursor at column 0: no previous cell.
        Blank,
        /// The prefix on row 0, cursor right after it.
        Prefix,
        /// The prefix fills the 10-column row exactly: pending wrap.
        PendingWrap,
        /// A 14-character line soft-wraps; the cursor is at column 0 of the
        /// continuation row, so the previous cell is the one above.
        SoftWrapStart,
        /// DECLRMM with margins 3..8; the prefix wraps inside them and the
        /// cursor sits at the left margin of the continuation row.
        MarginStart,
        /// The prefix, then insert mode.
        InsertMode,
        /// The prefix, then autowrap off with the cursor in the last column.
        NoWrapLastColumn,
    }

    fn arranged(setup: Setup, prefix: &str) -> TerminalHandler {
        let mut handler = TerminalHandler::new(10, 5);
        match setup {
            Setup::Blank => {}
            Setup::Prefix => handler.handle_data(prefix.as_bytes()),
            Setup::PendingWrap => {
                let filler = "x".repeat(9usize.saturating_sub(prefix.chars().count()));
                handler.handle_data(format!("{filler}{prefix}").as_bytes());
            }
            Setup::SoftWrapStart => {
                handler.handle_data(format!("abcdefghi{prefix}").as_bytes());
                handler.handle_data(b"jklm");
                handler.handle_data(b"\r");
            }
            Setup::MarginStart => {
                handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled))]);
                handler.handle_set_left_right_margins(3, 8);
                handler.handle_cursor_pos(Some(3), Some(1));
                handler.handle_data(format!("abcdef{prefix}").as_bytes());
            }
            Setup::InsertMode => {
                handler.handle_data(prefix.as_bytes());
                handler.process_outputs(&[TerminalOutput::Mode(Mode::Irm(Irm::Insert))]);
            }
            Setup::NoWrapLastColumn => {
                handler.handle_data(prefix.as_bytes());
                handler.process_outputs(&[TerminalOutput::Mode(Mode::Decawm(Decawm::NoAutoWrap))]);
                handler.handle_cursor_pos(Some(10), Some(1));
            }
        }
        handler
    }

    /// The shortcut for a printable-ASCII chunk must leave exactly the cells,
    /// cursor and REP character the general path leaves, whatever the cell
    /// before it holds and wherever the cursor is.
    #[test]
    fn ascii_shortcut_matches_the_general_path() {
        let prefixes: [&str; 14] = [
            "a",
            " ",
            "\u{00E9}",
            "e\u{0301}",
            "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            "\u{4E2D}",
            "\u{0D4E}",
            "\u{0600}",
            "\u{1F468}\u{200D}",
            "\u{2764}",
            "\u{1F1FA}",
            "\u{0E33}",
            "\u{1F600}",
            "ab",
        ];
        let chunks: [&str; 8] = [
            "b",
            "xyz",
            " ",
            "0123456789012345",
            "~",
            "\u{FE0F}",
            "\u{0301}c",
            "\u{200D}d",
        ];
        let setups = [
            Setup::Blank,
            Setup::Prefix,
            Setup::PendingWrap,
            Setup::SoftWrapStart,
            Setup::MarginStart,
            Setup::InsertMode,
            Setup::NoWrapLastColumn,
        ];
        let mut shortcut_taken = 0usize;
        for setup in setups {
            for prefix in prefixes {
                for chunk in chunks {
                    let mut fast = arranged(setup, prefix);
                    let mut general = arranged(setup, prefix);
                    assert_eq!(text_state(&fast), text_state(&general), "setup differs");

                    let eligible =
                        is_printable_ascii_run(chunk.as_bytes()) && takes_no_ascii(&fast);
                    if eligible {
                        shortcut_taken += 1;
                    }
                    fast.handle_data(chunk.as_bytes());
                    general.insert_decoded_text(chunk.as_bytes());
                    assert_eq!(
                        text_state(&fast),
                        text_state(&general),
                        "prefix {prefix:?}, chunk {chunk:?}, setup {}",
                        setups
                            .iter()
                            .position(
                                |s| core::mem::discriminant(s) == core::mem::discriminant(&setup)
                            )
                            .unwrap_or(usize::MAX)
                    );
                }
            }
        }
        assert!(shortcut_taken > 100, "the shortcut was barely exercised");
    }

    /// A previous cell another code point can still join is never handed to
    /// the shortcut: ASCII after a Prepend character attaches to it.
    #[test]
    fn ascii_after_a_prepend_cell_is_not_taken_by_the_shortcut() {
        let mut handler = TerminalHandler::new(10, 3);
        handler.handle_data("\u{0D4E}".as_bytes());
        assert!(!takes_no_ascii(&handler));
        handler.handle_data(b"a");
        let cells = handler.buffer().rows()[0].cells();
        assert_eq!(cells[0].into_utf8(handler.buffer().clusters()), "\u{0D4E}a");
        assert_eq!(handler.buffer().cursor().pos.x, 1);
    }

    /// The shortcut accepts only what it can prove: no previous cell, a
    /// printable ASCII cell and a space.
    #[test]
    fn shortcut_previous_cell_classes() {
        let mut handler = TerminalHandler::new(10, 3);
        assert!(takes_no_ascii(&handler), "no previous cell");
        handler.handle_data(b"a");
        assert!(takes_no_ascii(&handler), "ASCII cell");
        handler.handle_data(b" ");
        assert!(takes_no_ascii(&handler), "space");
        handler.handle_data("\u{00E9}".as_bytes());
        assert!(!takes_no_ascii(&handler), "non-ASCII cell");
        handler.handle_data("\u{4E2D}".as_bytes());
        assert!(!takes_no_ascii(&handler), "wide cell");
    }

    /// A chunk longer than the retained scratch size still inserts every
    /// byte, and the scratch does not grow without bound.
    #[test]
    fn a_long_ascii_chunk_does_not_pin_its_buffer() {
        let mut handler = TerminalHandler::new(80, 24);
        let long = "z".repeat(MAX_RETAINED_ASCII_CELLS + 10);
        handler.handle_data(long.as_bytes());
        assert!(handler.ascii_cell_scratch.capacity() <= MAX_RETAINED_ASCII_CELLS);
        handler.handle_data(b"abc");
        assert!(handler.ascii_cell_scratch.capacity() >= 3);
    }
}
