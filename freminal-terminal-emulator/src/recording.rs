//! FREC recording format types.
//!
//! This module defines the binary recording format for multi-window, multi-pane terminal
//! sessions. The format captures PTY I/O, topology changes, user input, and window lifecycle
//! events with microsecond timestamps.
//!
//! ## File Structure
//!
//! ```text
//! [File Header]  magic + version + flags + metadata_len + metadata (MessagePack)
//! [Event Stream] sequential variable-length records (v2) or compressed blocks (v3)
//! [Seek Index]   entry_count + (timestamp_us, file_offset) pairs
//! [Footer]       seek_index_offset + total_duration_us + total_events
//!                + (v3 only) dropped_events + magic
//! ```
//!
//! Version 2 stores event records back to back. Version 3 stores the same records inside
//! blocks (`stored_len` u32 LE, `raw_len` u32 LE, then a zlib stream that inflates to exactly
//! `raw_len` bytes of whole records); the header `Flags` field must equal
//! [`FLAG_DEFLATE_BLOCKS`]. The reader accepts both versions; the writer produces v3.
//!
//! The writer closes a block when its first event is a second old in recording time,
//! when it reaches about 1 MiB of raw records, and after a second without events, and
//! flushes every closed block. There is one seek index entry per block, pointing at the
//! block header. Events the recorder could not queue or store are counted in the
//! footer's `dropped_events`. After a write error the writer stops writing (the file
//! ends in a torn block) and counts every further event as dropped.
//!
//! The reader checks a v3 file against itself: `total_events` must equal the number
//! of events in the blocks, no block may be empty, and the seek index must have one
//! entry per block, in order, at the block's header offset and with its first event's
//! timestamp. A v2 file's footer and seek index are read as stored.
//!
//! ## Serialization
//!
//! Metadata and topology snapshots use `MessagePack` via `rmp_serde` for compact, self-describing
//! serialization. Event records use a fixed binary header (timestamp + type + length) with
//! `MessagePack` payloads. `MessagePack` was chosen over bincode for forward-compatible decoding
//! (field names preserved) and easy consumption from Python (the `msgpack` package) in
//! the `sequence_decoder` script.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use conv2::ValueFrom;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// File magic bytes identifying FREC files.
pub const FREC_MAGIC: &[u8; 4] = b"FREC";

/// Format version byte for FREC v2 (raw event records, 28-byte footer).
pub const FREC_VERSION_V2: u8 = 0x02;

/// Format version byte for FREC v3 (compressed event blocks, 36-byte footer): the
/// current version.
pub const FREC_VERSION: u8 = 0x03;

/// `Flags` value of a v3 file: the event region is a sequence of zlib-compressed blocks.
pub const FLAG_DEFLATE_BLOCKS: u32 = 1;

/// Size of a v3 block header: `stored_len` (4) + `raw_len` (4) = 8 bytes.
pub const BLOCK_HEADER_SIZE: usize = 8;

/// Largest `raw_len` a v3 block may declare, which is also the largest *encoded*
/// event record the writer accepts (a record that large sits alone in its block).
///
/// The cap applies to the encoded record, not to the payload it carries. A `Vec<u8>`
/// field is encoded as a `MessagePack` array of integers, and every byte of `0x80` or
/// above takes two bytes there, so a paste at the 64 MiB clipboard read cap can encode
/// to nearly 128 MiB. 144 MiB is twice that payload plus headroom for the record
/// header and the other fields.
pub const MAX_BLOCK_RAW_LEN: usize = 144 * 1024 * 1024;

/// Default limit on the summed `raw_len` of all blocks in one file.
pub const DEFAULT_MAX_TOTAL_RAW_LEN: usize = 1024 * 1024 * 1024;

/// Deepest `MessagePack` nesting accepted in the metadata or an event payload.
///
/// A pane tree nests one level per split, and decoding one costs about 6 KiB of stack
/// per level in a debug build, so the library's default limit of 1024 lets a file
/// overflow a 2 MiB thread stack. 128 levels need under half of one, and a layout
/// reaching the limit would need about 120 panes nested in one tab.
pub const MAX_NESTING_DEPTH: usize = 128;

/// Size of the file header before the metadata blob:
/// magic (4) + version (1) + flags (4) + `metadata_length` (4) = 13 bytes.
pub const HEADER_FIXED_SIZE: usize = 13;

/// Size of each seek index entry: `timestamp_us` (8) + `file_offset` (8) = 16 bytes.
pub const SEEK_INDEX_ENTRY_SIZE: usize = 16;

/// Size of the v2 file footer:
/// `seek_index_offset` (8) + `total_duration_us` (8) + `total_events` (8) + magic (4) = 28 bytes.
pub const FOOTER_SIZE_V2: usize = 28;

/// Size of the v3 file footer:
/// `seek_index_offset` (8) + `total_duration_us` (8) + `total_events` (8) +
/// `dropped_events` (8) + magic (4) = 36 bytes.
pub const FOOTER_SIZE_V3: usize = 36;

/// Size of each event record header:
/// `timestamp_us` (8) + `event_type` (1) + `payload_length` (4) = 13 bytes.
pub const EVENT_HEADER_SIZE: usize = 13;

// ---------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------

/// Top-level metadata block written in the file header.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordingMetadata {
    /// Freminal version string (e.g. "0.7.0").
    pub freminal_version: String,
    /// Unix epoch seconds when recording started.
    pub created_at: u64,
    /// The `TERM` that the `[shell] term` setting resolves to (e.g. "xterm-freminal", the
    /// default; "xterm-256color" on Windows). One value per recording, so a `TERM` set in
    /// an individual pane's or layout's `env` table is not reflected here.
    pub term: String,
    /// Full window/tab/pane tree at recording start.
    pub initial_topology: TopologySnapshot,
    /// Scrollback line limit.
    pub scrollback_limit: u32,
}

// ---------------------------------------------------------------------------
// Topology snapshots
// ---------------------------------------------------------------------------

/// Complete snapshot of all windows at a point in time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TopologySnapshot {
    /// All open windows.
    pub windows: Vec<WindowSnapshot>,
}

/// Snapshot of a single window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowSnapshot {
    /// Recording-local window ID (monotonically assigned, starting at 0).
    pub window_id: u32,
    /// Window position in pixels. `None` on Wayland where position is compositor-managed.
    pub position: Option<(i32, i32)>,
    /// Window size in pixels (width, height).
    pub size: (u32, u32),
    /// Tabs in this window.
    pub tabs: Vec<TabSnapshot>,
    /// ID of the active (focused) tab.
    pub active_tab: u32,
}

/// Snapshot of a single tab.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TabSnapshot {
    /// Recording-local tab ID.
    pub tab_id: u32,
    /// Parent window ID.
    pub window_id: u32,
    /// Pane layout tree.
    pub pane_tree: PaneTreeSnapshot,
    /// ID of the active (focused) pane.
    pub active_pane: u32,
    /// Pane ID if a pane is zoomed, `None` otherwise.
    pub zoomed_pane: Option<u32>,
}

/// Root of a pane layout tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaneTreeSnapshot {
    /// Root node of the tree.
    pub node: PaneNodeSnapshot,
}

/// Node in the pane layout tree — either a leaf pane or a split.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PaneNodeSnapshot {
    /// A terminal pane.
    Leaf {
        /// Recording-local pane ID.
        pane_id: u32,
        /// Terminal columns.
        cols: u32,
        /// Terminal rows.
        rows: u32,
        /// Current working directory (best-effort via `/proc`).
        cwd: Option<String>,
        /// Shell command.
        shell: Option<String>,
        /// Pane title.
        title: String,
    },
    /// A split containing two children.
    Split {
        /// Split orientation.
        direction: RecordingSplitDirection,
        /// Ratio of first child (0.0..1.0).
        ratio: f32,
        /// First child (left or top).
        first: Box<Self>,
        /// Second child (right or bottom).
        second: Box<Self>,
    },
}

/// Split direction for recording format (independent of GUI `SplitDirection` to keep the
/// recording format stable across GUI refactors).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RecordingSplitDirection {
    /// Left | Right — the divider is a vertical line.
    Horizontal,
    /// Top / Bottom — the divider is a horizontal line.
    Vertical,
}

// ---------------------------------------------------------------------------
// Event types
// ---------------------------------------------------------------------------

/// Event type discriminant. Encoded as a single `u8` in the event header.
// 0x05, 0x06, 0x07, 0x09, 0x0A and 0x0B are reserved: they were defined but never
// written, and `WindowLayout` carries what they described. Do not reuse them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum EventType {
    /// PTY output (terminal → screen).
    PtyOutput = 0x01,
    /// PTY input (keyboard → terminal).
    PtyInput = 0x02,
    /// Pane resize.
    PaneResize = 0x03,
    /// Window resize.
    WindowResize = 0x04,
    /// Pane closed.
    PaneClose = 0x08,
    /// Color theme changed.
    ThemeChange = 0x0C,
    /// Keyboard input event.
    KeyboardInput = 0x0D,
    /// Mouse move (debounced).
    MouseMove = 0x0E,
    /// Mouse button press/release.
    MouseButton = 0x0F,
    /// Mouse scroll.
    MouseScroll = 0x10,
    /// New window created.
    WindowCreate = 0x11,
    /// Window closed.
    WindowClose = 0x12,
    /// Window focus gained/lost.
    WindowFocus = 0x13,
    /// Clipboard paste into pane.
    ClipboardPaste = 0x14,
    /// Bell (audible/visual).
    BellEvent = 0x15,
    /// Text selection changed.
    SelectionEvent = 0x16,
    /// Window moved.
    WindowMove = 0x17,
    /// The whole layout of one window after it changed.
    WindowLayout = 0x18,
    /// The user reset the terminal.
    TerminalReset = 0x19,
    /// The user cleared a pane's scrollback.
    ScrollbackClear = 0x1A,
}

impl EventType {
    /// Convert from raw `u8` discriminant.
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x01 => Some(Self::PtyOutput),
            0x02 => Some(Self::PtyInput),
            0x03 => Some(Self::PaneResize),
            0x04 => Some(Self::WindowResize),
            0x08 => Some(Self::PaneClose),
            0x0C => Some(Self::ThemeChange),
            0x0D => Some(Self::KeyboardInput),
            0x0E => Some(Self::MouseMove),
            0x0F => Some(Self::MouseButton),
            0x10 => Some(Self::MouseScroll),
            0x11 => Some(Self::WindowCreate),
            0x12 => Some(Self::WindowClose),
            0x13 => Some(Self::WindowFocus),
            0x14 => Some(Self::ClipboardPaste),
            0x15 => Some(Self::BellEvent),
            0x16 => Some(Self::SelectionEvent),
            0x17 => Some(Self::WindowMove),
            0x18 => Some(Self::WindowLayout),
            0x19 => Some(Self::TerminalReset),
            0x1A => Some(Self::ScrollbackClear),
            _ => None,
        }
    }

    /// Convert to raw `u8` discriminant.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        self as u8
    }
}

// ---------------------------------------------------------------------------
// Event payloads
// ---------------------------------------------------------------------------

/// A single recording event with timestamp and typed payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordingEvent {
    /// Microseconds elapsed since recording start.
    pub timestamp_us: u64,
    /// Event payload.
    pub payload: EventPayload,
}

/// Typed event payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum EventPayload {
    /// PTY output data (terminal → screen).
    PtyOutput {
        /// Target pane.
        pane_id: u32,
        /// Raw PTY output bytes.
        data: Vec<u8>,
    },
    /// PTY input data (keyboard → terminal).
    PtyInput {
        /// Target pane.
        pane_id: u32,
        /// Raw bytes sent to PTY.
        data: Vec<u8>,
    },
    /// Pane terminal size changed.
    PaneResize {
        /// Target pane.
        pane_id: u32,
        /// New column count.
        cols: u32,
        /// New row count.
        rows: u32,
    },
    /// Window pixel size changed.
    WindowResize {
        /// Target window.
        window_id: u32,
        /// New width in pixels.
        width_px: u32,
        /// New height in pixels.
        height_px: u32,
    },
    /// Pane closed.
    PaneClose {
        /// Closed pane.
        pane_id: u32,
    },
    /// Color theme changed.
    ThemeChange {
        /// New theme name.
        theme_name: String,
    },
    /// Keyboard input.
    KeyboardInput {
        /// Window.
        window_id: u32,
        /// Target pane.
        pane_id: u32,
        /// Human-readable key name (e.g. "Ctrl+C").
        key_name: String,
        /// Modifier flags (bit 0=shift, 1=ctrl, 2=alt, 3=super).
        modifiers: u8,
        /// Raw bytes that were sent to the PTY.
        encoded: Vec<u8>,
    },
    /// Mouse move (debounced).
    MouseMove {
        /// Window.
        window_id: u32,
        /// Pane under cursor.
        pane_id: u32,
        /// Cell column.
        x: u32,
        /// Cell row.
        y: u32,
        /// Number of raw events coalesced into this one.
        coalesced_count: u32,
    },
    /// Mouse button press or release.
    MouseButton {
        /// Window.
        window_id: u32,
        /// Pane under cursor.
        pane_id: u32,
        /// Button number (0=left, 1=middle, 2=right).
        button: u8,
        /// `true` if pressed, `false` if released.
        pressed: bool,
        /// Cell column.
        x: u32,
        /// Cell row.
        y: u32,
    },
    /// Mouse scroll.
    MouseScroll {
        /// Window.
        window_id: u32,
        /// Pane under cursor.
        pane_id: u32,
        /// Horizontal scroll delta.
        delta_x: f32,
        /// Vertical scroll delta.
        delta_y: f32,
    },
    /// New window created.
    WindowCreate {
        /// New window ID.
        window_id: u32,
        /// Width in pixels.
        width_px: u32,
        /// Height in pixels.
        height_px: u32,
        /// X position.
        x: i32,
        /// Y position.
        y: i32,
    },
    /// Window closed.
    WindowClose {
        /// Closed window ID.
        window_id: u32,
    },
    /// Window focus gained or lost.
    WindowFocus {
        /// Window.
        window_id: u32,
        /// `true` if focused, `false` if unfocused.
        focused: bool,
    },
    /// Clipboard paste.
    ClipboardPaste {
        /// Target pane.
        pane_id: u32,
        /// Pasted content.
        data: Vec<u8>,
    },
    /// Bell event.
    BellEvent {
        /// Pane that triggered the bell.
        pane_id: u32,
        /// Bell type (0=audible, 1=visual).
        bell_type: u8,
    },
    /// Text selection.
    SelectionEvent {
        /// Pane.
        pane_id: u32,
        /// Selection start row.
        start_row: u32,
        /// Selection start column.
        start_col: u32,
        /// Selection end row.
        end_row: u32,
        /// Selection end column.
        end_col: u32,
        /// `true` if block/rectangular selection.
        is_block: bool,
    },
    /// Window moved.
    WindowMove {
        /// Window.
        window_id: u32,
        /// New X position.
        x: i32,
        /// New Y position.
        y: i32,
    },
    /// The whole layout of one window after it changed. It replaces everything a
    /// reader knew about that window's tabs and panes.
    ///
    /// A pane's `cwd` may be `None`: it is not read for these events. The window's
    /// position and pixel size are the values at that moment, and a change to them
    /// does not cause one of these events by itself.
    WindowLayout {
        /// The window as it now is.
        window: WindowSnapshot,
    },
    /// The user reset the terminal, and the reset took place at this point in the
    /// pane's output.
    TerminalReset {
        /// Target pane.
        pane_id: u32,
    },
    /// The user cleared the pane's scrollback.
    ScrollbackClear {
        /// Target pane.
        pane_id: u32,
    },
}

impl EventPayload {
    /// Returns the [`EventType`] discriminant for this payload.
    #[must_use]
    pub const fn event_type(&self) -> EventType {
        match self {
            Self::PtyOutput { .. } => EventType::PtyOutput,
            Self::PtyInput { .. } => EventType::PtyInput,
            Self::PaneResize { .. } => EventType::PaneResize,
            Self::WindowResize { .. } => EventType::WindowResize,
            Self::PaneClose { .. } => EventType::PaneClose,
            Self::ThemeChange { .. } => EventType::ThemeChange,
            Self::KeyboardInput { .. } => EventType::KeyboardInput,
            Self::MouseMove { .. } => EventType::MouseMove,
            Self::MouseButton { .. } => EventType::MouseButton,
            Self::MouseScroll { .. } => EventType::MouseScroll,
            Self::WindowCreate { .. } => EventType::WindowCreate,
            Self::WindowClose { .. } => EventType::WindowClose,
            Self::WindowFocus { .. } => EventType::WindowFocus,
            Self::ClipboardPaste { .. } => EventType::ClipboardPaste,
            Self::BellEvent { .. } => EventType::BellEvent,
            Self::SelectionEvent { .. } => EventType::SelectionEvent,
            Self::WindowMove { .. } => EventType::WindowMove,
            Self::WindowLayout { .. } => EventType::WindowLayout,
            Self::TerminalReset { .. } => EventType::TerminalReset,
            Self::ScrollbackClear { .. } => EventType::ScrollbackClear,
        }
    }
}

// ---------------------------------------------------------------------------
// Seek index
// ---------------------------------------------------------------------------

/// A single entry in the seek index.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeekIndexEntry {
    /// Microseconds elapsed since recording start.
    pub timestamp_us: u64,
    /// Byte offset from start of file to the event record.
    pub file_offset: u64,
}

// ---------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------

/// Errors that can occur during recording.
#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    /// I/O error during file write.
    #[error("recording I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Serialization error.
    #[error("recording serialization error: {0}")]
    Serialize(#[from] rmp_serde::encode::Error),
}

/// Per-pane recording context passed into input handlers.
///
/// Bundles the recording handle with the window and pane IDs needed to
/// emit events. Avoids threading three extra parameters through deep call
/// chains.
pub struct RecordingContext<'a> {
    /// The recording handle.
    pub handle: &'a RecordingHandle,
    /// Recording-local window identifier.
    pub window_id: u32,
    /// Recording-local pane identifier.
    pub pane_id: u32,
    /// The pane's shared echo-off flag (maintained by the PTY reader thread).
    ///
    /// Read at each input emit site so keystrokes typed at a password prompt
    /// are redacted — see [`redact_input_for_echo`].
    pub echo_off: &'a std::sync::atomic::AtomicBool,
}

impl RecordingContext<'_> {
    /// Emit a user-input event for this pane, redacting it if the pane's
    /// terminal echo is currently off.
    ///
    /// Use this (not [`RecordingHandle::emit`]) for every event that carries
    /// typed or pasted content.
    pub fn emit_input(&self, payload: EventPayload) {
        let echo = PtyEchoState::from_echo_off_flag(self.echo_off);
        self.handle.emit(redact_input_for_echo(payload, echo));
    }
}

/// Whether a pane's terminal is echoing typed characters back.
///
/// When echo is off (typically a password prompt) typed content is secret, so
/// the recorder must not store it. See [`redact_input_for_echo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtyEchoState {
    /// The terminal echoes input; typed content is recorded verbatim.
    Echoing,
    /// Echo is off; typed content is redacted from the recording.
    EchoOff,
}

impl PtyEchoState {
    /// Read the current state from a pane's shared echo-off flag.
    #[must_use]
    pub fn from_echo_off_flag(echo_off: &std::sync::atomic::AtomicBool) -> Self {
        if echo_off.load(std::sync::atomic::Ordering::Relaxed) {
            Self::EchoOff
        } else {
            Self::Echoing
        }
    }
}

/// Literal substituted for `KeyboardInput::key_name` while echo is off.
pub const REDACTED_KEY_NAME: &str = "<redacted>";

/// Redact the content of a user-input event while the pane's echo is off.
///
/// While [`PtyEchoState::EchoOff`]:
///
/// - [`EventPayload::KeyboardInput`] keeps its timing, window, pane and
///   modifiers, but `key_name` becomes [`REDACTED_KEY_NAME`] and `encoded`
///   becomes empty.
/// - [`EventPayload::ClipboardPaste`] and [`EventPayload::PtyInput`] keep
///   their pane but `data` becomes empty.
///
/// Every other payload, and every payload while echoing, passes through
/// unchanged. An empty payload is valid in the FREC format, so no format
/// change is involved.
#[must_use]
pub fn redact_input_for_echo(payload: EventPayload, echo: PtyEchoState) -> EventPayload {
    if echo == PtyEchoState::Echoing {
        return payload;
    }
    match payload {
        EventPayload::KeyboardInput {
            window_id,
            pane_id,
            modifiers,
            ..
        } => EventPayload::KeyboardInput {
            window_id,
            pane_id,
            key_name: REDACTED_KEY_NAME.to_string(),
            modifiers,
            encoded: Vec::new(),
        },
        EventPayload::ClipboardPaste { pane_id, .. } => EventPayload::ClipboardPaste {
            pane_id,
            data: Vec::new(),
        },
        EventPayload::PtyInput { pane_id, .. } => EventPayload::PtyInput {
            pane_id,
            data: Vec::new(),
        },
        other => other,
    }
}

/// Whether an event handed to a [`RecordingHandle`] reached the writer's queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventQueued {
    /// The event is in the queue. The writer may still fail to store it.
    Queued,
    /// The queue was full or the writer is gone; the event is lost and counted.
    Dropped,
}

/// Handle for sending recording events from any thread.
///
/// Cheaply cloneable. Dropping all clones signals the writer thread to finalize
/// and flush.
#[derive(Clone)]
pub struct RecordingHandle {
    tx: crossbeam_channel::Sender<RecordingEvent>,
    start: std::time::Instant,
    /// Events that could not be queued; shared with the writer, which reports the
    /// total in the footer.
    dropped: Arc<AtomicU64>,
    /// Whether the writer can still produce a complete file; shared with the writer.
    health: Arc<WriterHealth>,
}

/// Whether a recording's writer can still produce a complete file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingHealth {
    /// No write has failed and the writer has not died: the file is being written.
    Writing,
    /// The header, a block or the footer could not be written, or the writer thread
    /// panicked. The file is torn or has no footer, and this never reverts.
    Failed,
}

/// A callback run when a recording first becomes [`RecordingHealth::Failed`].
type FailureWake = Box<dyn Fn() + Send>;

/// The health of one recording, shared by every clone of its [`RecordingHandle`] and
/// by its writer.
///
/// The failed flag is only ever written while `wake` is locked, and the wake is only
/// stored or taken under the same lock. A writer marking the failure and a caller
/// registering a wake therefore cannot both miss each other: whichever takes the lock
/// second sees the other's effect, and the wake is taken out of the slot, so it runs
/// exactly once. The flag is atomic only so [`RecordingHandle::health`] can read it
/// without the lock.
struct WriterHealth {
    failed: std::sync::atomic::AtomicBool,
    wake: std::sync::Mutex<Option<FailureWake>>,
}

/// Run a failure wake, containing a panic in it.
///
/// A wake usually runs on the writer thread, which may already be unwinding or may be
/// inside a `Drop`; a second panic there would abort the process. A panicking wake is
/// the caller's bug, so its result is ignored rather than allowed to take the writer
/// down.
fn run_wake(wake: &FailureWake) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(wake));
}

impl WriterHealth {
    fn new() -> Self {
        Self {
            failed: std::sync::atomic::AtomicBool::new(false),
            wake: std::sync::Mutex::new(None),
        }
    }

    fn state(&self) -> RecordingHealth {
        if self.failed.load(Ordering::Acquire) {
            RecordingHealth::Failed
        } else {
            RecordingHealth::Writing
        }
    }

    /// Record the failure and run the registered wake, if any. Marking again does
    /// nothing, so every failure point may call it.
    fn mark_failed(&self) {
        let wake = {
            let mut slot = self
                .wake
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.failed.swap(true, Ordering::AcqRel) {
                return;
            }
            slot.take()
        };
        // Run outside the lock: the callback is foreign code.
        if let Some(wake) = wake {
            run_wake(&wake);
        }
    }

    /// Store `wake` to run on the failure, or run it now if that already happened.
    fn register_wake(&self, wake: FailureWake) {
        let mut slot = self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.failed.load(Ordering::Acquire) {
            // Run outside the lock: the callback is foreign code.
            drop(slot);
            run_wake(&wake);
        } else {
            *slot = Some(wake);
        }
    }
}

/// Shared, hot-swappable recording handle.
///
/// Wraps `Option<RecordingHandle>` in an [`arc_swap::ArcSwapOption`] so the
/// GUI can turn recording on and off at runtime.  Every pane owns a clone of
/// the same `Arc`; readers call [`arc_swap::ArcSwapOption::load_full`] to
/// observe the current handle (or `None` if recording is off).
///
/// When recording is started at runtime, the GUI stores a fresh
/// [`RecordingHandle`] in the swap — all existing and future panes begin
/// emitting events on the next check.  When stopped, the GUI stores `None`
/// and drops its own clone + the matching [`RecordingJoinHandle`] to let the
/// writer thread finalize the file.
pub type RecordingSwap = std::sync::Arc<arc_swap::ArcSwapOption<RecordingHandle>>;

/// Construct an empty [`RecordingSwap`] representing "not recording".
#[must_use]
pub fn empty_recording_swap() -> RecordingSwap {
    std::sync::Arc::new(arc_swap::ArcSwapOption::const_empty())
}

impl RecordingHandle {
    /// Send an event to the recording writer thread.
    ///
    /// Events are dropped on a full channel to avoid blocking the PTY/GUI threads
    /// (uses `try_send`); each drop is counted and reported in the file's footer.
    pub fn send(&self, event: RecordingEvent) {
        let _ = self.try_send(event);
    }

    /// [`Self::send`], saying whether the event was queued, so a caller that must
    /// not lose one can send it again later.
    #[must_use]
    pub fn try_send(&self, event: RecordingEvent) -> EventQueued {
        // Best-effort: never block production threads.
        if self.tx.try_send(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            EventQueued::Dropped
        } else {
            EventQueued::Queued
        }
    }

    /// Compute the current timestamp in microseconds since recording start.
    #[must_use]
    pub fn timestamp_us(&self) -> u64 {
        let elapsed = self.start.elapsed();
        // Truncation is acceptable: u64 microseconds covers ~584,942 years.
        #[allow(clippy::cast_possible_truncation)]
        let us = elapsed.as_micros() as u64;
        us
    }

    /// Build and send an event with the current timestamp.
    pub fn emit(&self, payload: EventPayload) {
        let _ = self.try_emit(payload);
    }

    /// [`Self::emit`], saying whether the event was queued.
    #[must_use]
    pub fn try_emit(&self, payload: EventPayload) -> EventQueued {
        self.try_send(RecordingEvent {
            timestamp_us: self.timestamp_us(),
            payload,
        })
    }

    /// [`Self::try_emit`] for an event that no later one will make up for: if
    /// the queue is full, wait for room until `deadline`.
    ///
    /// The calling thread blocks, so this is for the end of a window or of a
    /// recording, never for the ordinary flow of events. With room in the
    /// queue it returns at once, even past the deadline, and so it does when
    /// the writer is gone.
    #[must_use]
    pub fn emit_by(&self, payload: EventPayload, deadline: std::time::Instant) -> EventQueued {
        let event = RecordingEvent {
            timestamp_us: self.timestamp_us(),
            payload,
        };
        if self.tx.send_deadline(event, deadline).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            EventQueued::Dropped
        } else {
            EventQueued::Queued
        }
    }

    /// Whether this recording's writer can still produce a complete file.
    ///
    /// Lock-free, so it is cheap enough to poll every frame. It is per recording: a
    /// recording started after a failed one is [`RecordingHealth::Writing`].
    #[must_use]
    pub fn health(&self) -> RecordingHealth {
        self.health.state()
    }

    /// Run `wake` once, on the writer's thread, when the recording first becomes
    /// [`RecordingHealth::Failed`], so an idle UI can learn of the failure without
    /// polling.
    ///
    /// If the recording has already failed, `wake` runs at once on the calling thread.
    /// A second registration replaces a first that has not run yet. The callback must
    /// neither block nor panic: it may run on the writer thread while that thread is
    /// exiting. A panic is caught there and discarded.
    pub fn wake_on_failure(&self, wake: Box<dyn Fn() + Send>) {
        self.health.register_wake(wake);
    }
}

/// Longest an open block may sit unwritten while no events arrive.
///
/// After this much silence the writer closes the open block, so a crash or a killed
/// process loses at most the last second or so of a quiet session.
const IDLE_CLOSE: std::time::Duration = std::time::Duration::from_secs(1);

/// Recording-time span of one block: an event whose timestamp is at least this far
/// past the block's first event starts a new block. Each block gets one seek index
/// entry, so this is also the seek granularity.
const BLOCK_TIME_SPAN_US: u64 = 1_000_000;

/// Raw (uncompressed) size at which the open block is closed.
const BLOCK_TARGET_RAW_LEN: usize = 1024 * 1024;

/// Compression level of every block: zlib level 1.
///
/// Chosen over the default level because a slower writer lets the bounded event
/// channel fill and drops events under a flood of output, which costs more than the
/// extra bytes on disk.
const COMPRESSION_LEVEL: flate2::Compression = flate2::Compression::fast();

/// Room kept above [`BLOCK_TARGET_RAW_LEN`] in the open block's buffer, so the record
/// that crosses the target does not reallocate it.
const BLOCK_BUFFER_SLACK: usize = 64 * 1024;

/// Capacity above which the open block's buffer is shrunk after a block closes: a
/// single large event can grow it far past the target, but ordinary traffic should
/// keep reusing the same allocation.
const BLOCK_BUFFER_SHRINK_ABOVE: usize = 4 * BLOCK_TARGET_RAW_LEN;

/// Whether an encoded event record is too large for any block (it must fit the
/// `raw_len` limit the reader enforces).
const fn exceeds_block_limit(record_len: usize) -> bool {
    record_len > MAX_BLOCK_RAW_LEN
}

/// Build an [`std::io::Error`] for a length that does not fit the format's `u32` field.
fn length_overflow(what: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("{what} does not fit in 32 bits"),
    )
}

/// Whether the sink of a [`BlockWriter`] can still be written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinkState {
    /// Every write so far has succeeded.
    Writable,
    /// A write failed. The file may end in a torn block, so nothing more is written
    /// (a later block would be unreachable behind it, and a footer would describe a
    /// file that is not what it says); every further event is counted as dropped.
    Failed,
}

/// Pure v3 writer: turns events into blocks on any [`Write`] sink.
///
/// It tracks the file offset itself (no `Seek`), keeps the open block's raw bytes, and
/// records one seek entry per block. It owns no thread and no clock, so every
/// block-boundary rule can be exercised deterministically; [`run_writer`] drives it
/// from the event channel.
struct BlockWriter<W: Write> {
    out: W,
    /// Bytes written to `out` so far, which is the offset of the next byte.
    offset: u64,
    /// Whole event records of the open block.
    raw: Vec<u8>,
    /// Timestamp of the first event in the open block; `None` when no block is open.
    first_ts: Option<u64>,
    /// Number of events in the open block.
    open_events: u64,
    seek_entries: Vec<SeekIndexEntry>,
    /// Events in blocks that reached the sink; the footer's `total_events`.
    events_written: u64,
    last_timestamp_us: u64,
    /// Events lost before reaching the writer (full channel) or refused by it
    /// (oversized, unencodable, or arriving after a write failure); written to the
    /// footer.
    dropped: Arc<AtomicU64>,
    state: SinkState,
    /// Shared with the recording handle; marked at every point the file stops being
    /// completable.
    health: Arc<WriterHealth>,
}

impl<W: Write> BlockWriter<W> {
    fn new(out: W, dropped: Arc<AtomicU64>) -> Self {
        Self {
            out,
            offset: 0,
            raw: Vec::with_capacity(BLOCK_TARGET_RAW_LEN + BLOCK_BUFFER_SLACK),
            first_ts: None,
            open_events: 0,
            seek_entries: Vec::new(),
            events_written: 0,
            last_timestamp_us: 0,
            dropped,
            state: SinkState::Writable,
            health: Arc::new(WriterHealth::new()),
        }
    }

    /// Stop writing for good and publish the failure on the recording handle.
    fn enter_failed_state(&mut self) {
        self.state = SinkState::Failed;
        self.health.mark_failed();
    }

    /// Write `bytes` and advance the tracked offset.
    fn write_tracked(&mut self, bytes: &[u8]) -> Result<(), RecordingError> {
        self.out.write_all(bytes)?;
        self.offset = self
            .offset
            .saturating_add(u64::value_from(bytes.len()).unwrap_or(u64::MAX));
        Ok(())
    }

    /// Write the fixed file header and serialized metadata.
    fn write_header(&mut self, metadata: &RecordingMetadata) -> Result<(), RecordingError> {
        let result = self.try_write_header(metadata);
        if result.is_err() {
            self.enter_failed_state();
        }
        result
    }

    fn try_write_header(&mut self, metadata: &RecordingMetadata) -> Result<(), RecordingError> {
        let metadata_bytes = rmp_serde::to_vec_named(metadata)?;
        let metadata_len = u32::try_from(metadata_bytes.len())
            .map_err(|_| length_overflow("recording metadata"))?;

        self.write_tracked(FREC_MAGIC)?;
        self.write_tracked(&[FREC_VERSION])?;
        self.write_tracked(&FLAG_DEFLATE_BLOCKS.to_le_bytes())?;
        self.write_tracked(&metadata_len.to_le_bytes())?;
        self.write_tracked(&metadata_bytes)?;
        self.out.flush()?;
        Ok(())
    }

    /// Serialize one event as a record at the end of the open block's buffer:
    /// timestamp (8) + type (1) + payload length (4) + `MessagePack` payload. Returns
    /// the record's length.
    ///
    /// On error the buffer is left as it was.
    fn append_record(&mut self, event: &RecordingEvent) -> Result<usize, RecordingError> {
        let start = self.raw.len();
        let result = self.write_record_at_end(event, start);
        if result.is_err() {
            self.raw.truncate(start);
        }
        result
    }

    fn write_record_at_end(
        &mut self,
        event: &RecordingEvent,
        start: usize,
    ) -> Result<usize, RecordingError> {
        self.raw
            .extend_from_slice(&event.timestamp_us.to_le_bytes());
        self.raw.push(event.payload.event_type().to_u8());
        self.raw.extend_from_slice(&[0; 4]);
        rmp_serde::encode::write_named(&mut self.raw, &event.payload)?;

        let payload_len = self.raw.len() - start - EVENT_HEADER_SIZE;
        let payload_len_field =
            u32::try_from(payload_len).map_err(|_| length_overflow("event payload"))?;
        let len_at = start + EVENT_HEADER_SIZE - 4;
        if let Some(field) = self.raw.get_mut(len_at..len_at + 4) {
            field.copy_from_slice(&payload_len_field.to_le_bytes());
        }
        Ok(self.raw.len() - start)
    }

    /// Remove the record serialized at `start`, and give back the memory it grew the
    /// buffer to: a record over the block limit can be very large, and with no block
    /// open nothing else would shrink the buffer.
    fn discard_record(&mut self, start: usize) {
        self.raw.truncate(start);
        self.shrink_oversized_buffer();
    }

    /// Shrink the block buffer back to its normal size if one large record grew it
    /// far past that.
    fn shrink_oversized_buffer(&mut self) {
        if self.raw.capacity() > BLOCK_BUFFER_SHRINK_ABOVE {
            self.raw
                .shrink_to(BLOCK_TARGET_RAW_LEN + BLOCK_BUFFER_SLACK);
        }
    }

    /// Count an event the writer could not store.
    fn count_dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Add an event to the open block, closing blocks at the time-span and size
    /// boundaries.
    ///
    /// An event that cannot be encoded, or whose record is larger than any block may
    /// be, is not written; it is counted as dropped and logged without its content.
    /// After a write failure every event is counted as dropped.
    ///
    /// # Errors
    ///
    /// Returns the error of the block write triggered by this event, which is also
    /// the write failure that stops the writer; the event itself is then counted as
    /// dropped.
    fn push_event(&mut self, event: &RecordingEvent) -> Result<(), RecordingError> {
        if self.state == SinkState::Failed {
            self.count_dropped();
            return Ok(());
        }

        let record_start = self.raw.len();
        match self.append_record(event) {
            Ok(len) if !exceeds_block_limit(len) => {}
            Ok(len) => {
                warn!(
                    "FREC recording: dropping {:?} event of {} bytes: larger than the block limit",
                    event.payload.event_type(),
                    len
                );
                self.discard_record(record_start);
                self.count_dropped();
                return Ok(());
            }
            Err(e) => {
                warn!(
                    "FREC recording: dropping {:?} event: {e}",
                    event.payload.event_type()
                );
                self.count_dropped();
                return Ok(());
            }
        }

        let mut result = Ok(());
        if let Some(first_ts) = self.first_ts {
            let span_ended = event.timestamp_us >= first_ts.saturating_add(BLOCK_TIME_SPAN_US);
            // The new record is already at the end of the buffer.
            let would_overflow = self.raw.len() > BLOCK_TARGET_RAW_LEN;
            if span_ended || would_overflow {
                result = self.close_block_before(record_start);
                if result.is_err() {
                    // The write failed: the open block's events are already counted
                    // as dropped; this one never joins a block.
                    self.raw.clear();
                    self.count_dropped();
                    return result;
                }
            }
        }

        self.first_ts.get_or_insert(event.timestamp_us);
        self.open_events += 1;
        self.last_timestamp_us = event.timestamp_us;

        if self.raw.len() >= BLOCK_TARGET_RAW_LEN {
            let closed = self.close_block();
            result = result.and(closed);
        }
        result
    }

    /// Close the open block, if any, because no event has arrived for a while.
    fn idle_tick(&mut self) -> Result<(), RecordingError> {
        self.close_block()
    }

    /// Compress and write the open block and flush it, so a crash keeps every
    /// closed block. Does nothing when no block is open.
    fn close_block(&mut self) -> Result<(), RecordingError> {
        self.close_block_before(self.raw.len())
    }

    /// Close the open block, which is `raw[..block_len]`; the bytes after it (a record
    /// just serialized that belongs to the next block) become the start of the buffer.
    ///
    /// If the write fails the block's events are counted as dropped and the writer
    /// enters [`SinkState::Failed`]: retrying could duplicate a partially written
    /// block, and a block written after a torn one could not be reached.
    fn close_block_before(&mut self, block_len: usize) -> Result<(), RecordingError> {
        let Some(first_ts) = self.first_ts.take() else {
            return Ok(());
        };
        let events = std::mem::take(&mut self.open_events);
        let result = self.write_block(first_ts, block_len);
        if result.is_ok() {
            self.events_written += events;
        } else {
            self.enter_failed_state();
            self.dropped.fetch_add(events, Ordering::Relaxed);
        }

        let total = self.raw.len();
        self.raw.copy_within(block_len..total, 0);
        self.raw.truncate(total - block_len);
        self.shrink_oversized_buffer();
        result
    }

    fn write_block(&mut self, first_ts: u64, block_len: usize) -> Result<(), RecordingError> {
        let block = self.raw.get(..block_len).unwrap_or_default();
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), COMPRESSION_LEVEL);
        encoder.write_all(block)?;
        let stored = encoder.finish()?;

        let stored_len =
            u32::try_from(stored.len()).map_err(|_| length_overflow("compressed block"))?;
        let raw_len =
            u32::try_from(block_len).map_err(|_| length_overflow("uncompressed block"))?;

        let block_offset = self.offset;
        self.write_tracked(&stored_len.to_le_bytes())?;
        self.write_tracked(&raw_len.to_le_bytes())?;
        self.write_tracked(&stored)?;
        self.seek_entries.push(SeekIndexEntry {
            timestamp_us: first_ts,
            file_offset: block_offset,
        });
        self.out.flush()?;
        Ok(())
    }

    /// Close the open block, then write the seek index and footer and flush.
    ///
    /// After a write failure this writes nothing: the file already ends in a torn
    /// block, and a footer after it would make it look finished.
    fn finalize(&mut self) -> Result<(), RecordingError> {
        let closed = self.close_block();
        if self.state == SinkState::Failed {
            return closed;
        }
        let tail = self.write_tail();
        if tail.is_err() {
            self.enter_failed_state();
        }
        closed.and(tail)
    }

    fn write_tail(&mut self) -> Result<(), RecordingError> {
        let seek_index_offset = self.offset;

        let entry_count = u64::value_from(self.seek_entries.len()).unwrap_or(u64::MAX);
        let mut tail = Vec::with_capacity(
            8 + self.seek_entries.len() * SEEK_INDEX_ENTRY_SIZE + FOOTER_SIZE_V3,
        );
        tail.extend_from_slice(&entry_count.to_le_bytes());
        for entry in &self.seek_entries {
            tail.extend_from_slice(&entry.timestamp_us.to_le_bytes());
            tail.extend_from_slice(&entry.file_offset.to_le_bytes());
        }

        // Footer: seek_index_offset + total_duration + total_events + dropped + magic.
        // The senders are all gone before the writer finalizes, and a channel
        // disconnect is ordered after every increment made before a sender dropped,
        // so a relaxed read here sees the complete count.
        tail.extend_from_slice(&seek_index_offset.to_le_bytes());
        tail.extend_from_slice(&self.last_timestamp_us.to_le_bytes());
        tail.extend_from_slice(&self.events_written.to_le_bytes());
        tail.extend_from_slice(&self.dropped.load(Ordering::Relaxed).to_le_bytes());
        tail.extend_from_slice(FREC_MAGIC);

        self.write_tracked(&tail)?;
        self.out.flush()?;
        Ok(())
    }
}

/// Writer thread body: header, then events until every sender is gone, then the
/// seek index and footer. An idle channel closes the open block every `idle_close`.
///
/// `control` carries [`WriterControl`] requests from [`flush_active_recordings`].
///
/// Returns [`WriterExit::Finalized`] only when the seek index and footer were
/// written and no write failed on the way.
fn run_writer<W: Write>(
    mut writer: BlockWriter<W>,
    rx: &crossbeam_channel::Receiver<RecordingEvent>,
    control: crossbeam_channel::Receiver<WriterControl>,
    metadata: &RecordingMetadata,
    idle_close: std::time::Duration,
) -> WriterExit {
    if let Err(e) = writer.write_header(metadata) {
        error!("FREC recording: failed to write header: {e}");
        return WriterExit::Failed;
    }

    let mut control = control;
    loop {
        crossbeam_channel::select! {
            recv(rx) -> message => match message {
                Ok(event) => {
                    if let Err(e) = writer.push_event(&event) {
                        error!("FREC recording: failed to write block, dropping the rest of the recording: {e}");
                    }
                }
                Err(_) => break,
            },
            recv(control) -> message => match message {
                Ok(WriterControl::Flush(ack)) => {
                    // Events queued before the request must reach the block first;
                    // the select above picks between ready channels at random.
                    // Only the events already queued now are drained: producers
                    // that keep sending faster than the writer would otherwise
                    // keep this loop, and the flush, from ever finishing.
                    let queued = rx.len();
                    for _ in 0..queued {
                        let Ok(event) = rx.try_recv() else { break };
                        if let Err(e) = writer.push_event(&event) {
                            error!("FREC recording: failed to write block, dropping the rest of the recording: {e}");
                        }
                    }
                    if let Err(e) = writer.close_block() {
                        error!("FREC recording: failed to write block, dropping the rest of the recording: {e}");
                    }
                    let _ = ack.send(());
                }
                // Every control sender is gone: stop selecting on it, or the
                // closed channel would be ready on every pass.
                Err(_) => control = crossbeam_channel::never(),
            },
            default(idle_close) => {
                if let Err(e) = writer.idle_tick() {
                    error!("FREC recording: failed to write block, dropping the rest of the recording: {e}");
                }
            }
        }
    }

    let finalized = writer.finalize();
    if let Err(e) = &finalized {
        error!("FREC recording: failed to finalize: {e}");
    }
    // A write that failed earlier leaves `finalize` with nothing to report, but the
    // file still ends in a torn block and has no footer.
    if finalized.is_ok() && writer.state != SinkState::Failed {
        WriterExit::Finalized
    } else {
        WriterExit::Failed
    }
}

/// Name of the writer thread; a flush requested from it cannot be answered.
const WRITER_THREAD_NAME: &str = "freminal-recording-writer";

/// A request to a running writer thread.
enum WriterControl {
    /// Write the open block and flush it, then acknowledge on the channel. The seek
    /// index and footer are not written: the recording continues afterwards.
    Flush(crossbeam_channel::Sender<()>),
}

/// How a writer thread ended, as reported to [`finish_recordings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriterExit {
    /// The seek index and footer were written and no write failed.
    Finalized,
    /// The header, a block or the footer could not be written, or the thread
    /// panicked: the file is torn or has no footer.
    Failed,
}

/// How [`finish_recordings`] ended.
///
/// When more than one applies the order is `TimedOut`, then `WriterFailed`, then
/// `AllFinished`: a recording that may still be written to is reported before one
/// known to be damaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishOutcome {
    /// Every registered writer wrote its seek index and footer and exited.
    AllFinished,
    /// At least one writer was still running when the time limit passed, typically
    /// because a [`RecordingHandle`] clone is still alive.
    TimedOut,
    /// Every registered writer exited in time, but a writer (one of them, or one
    /// that ended earlier in the process) did not write a complete file: a write
    /// failed or the writer thread panicked.
    WriterFailed,
}

/// A running writer thread, as seen by the process-wide registry.
struct ActiveWriter {
    id: u64,
    control: crossbeam_channel::Sender<WriterControl>,
    /// Receives how the writer ended, once it is exiting.
    done: crossbeam_channel::Receiver<WriterExit>,
}

/// Every writer thread that is running, so a panic hook or the exit path can reach
/// recordings without holding their handles.
static ACTIVE_WRITERS: std::sync::Mutex<Vec<ActiveWriter>> = std::sync::Mutex::new(Vec::new());

/// Source of unique [`ActiveWriter::id`] values.
static NEXT_WRITER_ID: AtomicU64 = AtomicU64::new(0);

/// Writers that have ended in [`WriterExit::Failed`] (a failed write or a panic) since
/// the process started.
///
/// A failed writer deregisters as it exits, so a later [`finish_recordings`] cannot
/// find it in the registry; this count is how that failure survives until shutdown.
/// It is never reset outside tests: a recording that failed and was replaced by a
/// good one is still a broken file.
static FAILED_WRITERS: AtomicU64 = AtomicU64::new(0);

/// Remove a writer from the registry (poison-tolerant).
fn deregister_writer(id: u64) {
    ACTIVE_WRITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|w| w.id != id);
}

/// How long one wait on a registered writer may last.
#[derive(Clone, Copy)]
enum WaitLimit {
    /// Until a shared deadline.
    Until(std::time::Instant),
    /// For this long from now (the deadline was not representable).
    Each(std::time::Duration),
}

impl WaitLimit {
    fn new(timeout: std::time::Duration) -> Self {
        std::time::Instant::now()
            .checked_add(timeout)
            .map_or(Self::Each(timeout), Self::Until)
    }

    /// Wait for a message or disconnection, until the limit passes.
    fn recv<T>(
        self,
        rx: &crossbeam_channel::Receiver<T>,
    ) -> Result<T, crossbeam_channel::RecvTimeoutError> {
        match self {
            Self::Until(deadline) => rx.recv_deadline(deadline),
            Self::Each(timeout) => rx.recv_timeout(timeout),
        }
    }

    /// Wait for a message or disconnection; `false` when the limit passed first.
    fn wait<T>(self, rx: &crossbeam_channel::Receiver<T>) -> bool {
        !matches!(
            self.recv(rx),
            Err(crossbeam_channel::RecvTimeoutError::Timeout)
        )
    }
}

/// Write out the open block of every running recording, so a crash keeps what has
/// been recorded so far.
///
/// Waits at most `timeout` in total for the writers to answer. It never panics and
/// never blocks past the limit, so it may run inside a panic hook; if the registry
/// is locked (the panicking thread may hold it) or the caller is a writer thread, it
/// returns without doing anything. It writes no seek index or footer: a recording
/// that is flushed and then abandoned stays readable only up to its last block.
pub fn flush_active_recordings(timeout: std::time::Duration) {
    if std::thread::current().name() == Some(WRITER_THREAD_NAME) {
        return;
    }

    let controls: Vec<crossbeam_channel::Sender<WriterControl>> = match ACTIVE_WRITERS.try_lock() {
        Ok(writers) => writers.iter().map(|w| w.control.clone()).collect(),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned
            .into_inner()
            .iter()
            .map(|w| w.control.clone())
            .collect(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };

    let acks: Vec<crossbeam_channel::Receiver<()>> = controls
        .iter()
        .filter_map(|control| {
            let (ack_tx, ack_rx) = crossbeam_channel::bounded(1);
            control
                .send(WriterControl::Flush(ack_tx))
                .ok()
                .map(|()| ack_rx)
        })
        .collect();

    let limit = WaitLimit::new(timeout);
    for ack in &acks {
        limit.wait(ack);
    }
}

/// The exit reports of every writer that is running now.
fn running_writers() -> Vec<crossbeam_channel::Receiver<WriterExit>> {
    ACTIVE_WRITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|w| w.done.clone())
        .collect()
}

/// Wait at most `timeout` in total for each of `done` to report.
fn wait_for_writers(
    done: &[crossbeam_channel::Receiver<WriterExit>],
    timeout: std::time::Duration,
) -> FinishOutcome {
    let limit = WaitLimit::new(timeout);
    let mut outcome = FinishOutcome::AllFinished;
    for rx in done {
        match limit.recv(rx) {
            Ok(WriterExit::Finalized) => {}
            // A writer that vanished without reporting cannot be confirmed finished.
            Ok(WriterExit::Failed) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                outcome = FinishOutcome::WriterFailed;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => return FinishOutcome::TimedOut,
        }
    }
    outcome
}

/// Stop recording and wait until every running recording has written its seek
/// index and footer.
///
/// Detached PTY threads keep clones of `swap`, so a writer only sees its channel
/// close once the handle is removed from it; this stores `None` there. The writers
/// running at that moment are noted first, so one that finishes (or fails) before
/// the wait begins is still reported. Waits at most `timeout` in total.
///
/// A [`RecordingHandle`] clone held elsewhere keeps its writer open: that writer
/// is reported as [`FinishOutcome::TimedOut`].
///
/// A writer that failed or panicked earlier in the process, and so is no longer
/// running, is reported too: [`FinishOutcome::WriterFailed`] is sticky for the rest
/// of the process, even if a later recording finishes cleanly, because the earlier
/// file is still broken.
#[must_use]
pub fn finish_recordings(swap: &RecordingSwap, timeout: std::time::Duration) -> FinishOutcome {
    let done = running_writers();
    swap.store(None);
    // The count is read only after every snapshotted writer has been waited for (see
    // `WriterRegistration::drop` for why no failure can then be missed).
    match wait_for_writers(&done, timeout) {
        FinishOutcome::AllFinished if FAILED_WRITERS.load(Ordering::Acquire) > 0 => {
            FinishOutcome::WriterFailed
        }
        outcome => outcome,
    }
}

/// A panic hook, as accepted by [`std::panic::set_hook`].
pub type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>;

/// Build a panic hook that runs `previous` and then [`flush_active_recordings`]
/// with `timeout`.
pub fn chain_flush_on_panic(previous: PanicHook, timeout: std::time::Duration) -> PanicHook {
    Box::new(move |info| {
        previous(info);
        flush_active_recordings(timeout);
    })
}

/// Create (or truncate) the recording output file with owner-only permissions
/// on Unix.
///
/// `OpenOptionsExt::mode` only applies when the file is created, so a
/// pre-existing regular file with wider permissions is tightened via `fchmod`
/// *before* it is truncated and written. Non-regular paths (e.g. `/dev/null`)
/// are left untouched. On non-Unix platforms this is `File::create`.
fn create_recording_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        let meta = file.metadata()?;
        if meta.is_file() {
            if meta.permissions().mode() & 0o077 != 0 {
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.set_len(0)?;
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::create(path)
    }
}

/// Handle returned alongside [`RecordingHandle`] to allow callers to
/// deterministically wait for the writer thread to finish after all
/// [`RecordingHandle`] clones have been dropped.
pub struct RecordingJoinHandle {
    inner: Option<std::thread::JoinHandle<()>>,
    /// The recording's health, shared with its writer.
    health: Arc<WriterHealth>,
}

impl RecordingJoinHandle {
    /// The recording's health.
    ///
    /// Read it after [`join`](Self::join) for the final state: a failure while
    /// the writer drained its queue or wrote the footer is only visible then. It
    /// holds no sender, so it never keeps the writer alive.
    #[must_use]
    pub fn health(&self) -> RecordingHealth {
        self.health.state()
    }

    /// Block until the writer thread has finalized the file and exited.
    ///
    /// This is a no-op if already joined.
    pub fn join(&mut self) {
        if let Some(h) = self.inner.take() {
            let _ = h.join();
        }
    }
}

/// Removes a writer thread's registry entry and reports how the writer ended when
/// dropped, so a writer that panics is deregistered while it unwinds, not left
/// behind for [`flush_active_recordings`] and [`finish_recordings`] to wait on.
///
/// `exit` starts as [`WriterExit::Failed`]; only a writer that ran to a complete
/// file sets it to `Finalized`, so a panic reports a failure.
struct WriterRegistration {
    id: u64,
    done: crossbeam_channel::Sender<WriterExit>,
    exit: WriterExit,
    /// Marked failed on a failed exit, which is how a panic reaches the handle.
    health: Arc<WriterHealth>,
}

impl WriterRegistration {
    const fn new(
        id: u64,
        done: crossbeam_channel::Sender<WriterExit>,
        health: Arc<WriterHealth>,
    ) -> Self {
        Self {
            id,
            done,
            exit: WriterExit::Failed,
            health,
        }
    }
}

/// Test hook: stops the guard of one writer between its two exit steps, so a test can
/// observe the registry and the failure count in the middle of the exit. Compiled out
/// of every non-test build.
#[cfg(test)]
struct GuardPause {
    writer: u64,
    reached: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
}

#[cfg(test)]
static GUARD_PAUSE: std::sync::Mutex<Option<GuardPause>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn pause_guard_midway(writer: u64) {
    let pause = GUARD_PAUSE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|pause| pause.writer == writer)
        .map(|pause| (pause.reached.clone(), pause.release.clone()));
    if let Some((reached, release)) = pause {
        let _ = reached.send(());
        let _ = release.recv();
    }
}

impl Drop for WriterRegistration {
    fn drop(&mut self) {
        // The order matters to `finish_recordings`, which snapshots the registry and
        // later reads `FAILED_WRITERS`. A writer is either in that snapshot, and then
        // its `Failed` reaches the waiter on `done`, which is sent last; or it left the
        // registry before the snapshot took the registry lock. The increment is
        // sequenced before the deregistration, and the registry mutex orders the
        // deregistration before the snapshot, so the increment happens-before the
        // waiter's load; the Release/Acquire pair states that without relying on the
        // mutex. Deregistering first would let the snapshot miss the writer and the
        // load miss the increment.
        if self.exit == WriterExit::Failed {
            FAILED_WRITERS.fetch_add(1, Ordering::Release);
        }
        #[cfg(test)]
        pause_guard_midway(self.id);
        deregister_writer(self.id);
        let _ = self.done.send(self.exit);
        if self.exit == WriterExit::Failed {
            // Already marked by every failure the writer noticed; this covers a
            // panic, which no failure point sees. It comes last because it runs the
            // caller's wake, which must not delay the exit report.
            self.health.mark_failed();
        }
    }
}

/// Register a writer and spawn the thread that drains `rx` through `writer`. Returns
/// the registry id of the writer with its thread.
///
/// `dropped` is the counter the senders increment for events they could not queue; the
/// writer adds its own refusals and writes the total into the footer. An open block is
/// closed after `idle_close` without events.
fn spawn_writer_thread<W: Write + Send + 'static>(
    writer: BlockWriter<W>,
    metadata: RecordingMetadata,
    rx: crossbeam_channel::Receiver<RecordingEvent>,
    idle_close: std::time::Duration,
) -> Result<(u64, std::thread::JoinHandle<()>), RecordingError> {
    let id = NEXT_WRITER_ID.fetch_add(1, Ordering::Relaxed);
    let (control_tx, control_rx) = crossbeam_channel::unbounded();
    let (done_tx, done_rx) = crossbeam_channel::bounded(1);
    let health = Arc::clone(&writer.health);
    ACTIVE_WRITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(ActiveWriter {
            id,
            control: control_tx,
            done: done_rx,
        });

    let spawned = std::thread::Builder::new()
        .name(WRITER_THREAD_NAME.to_string())
        .spawn(move || {
            let mut registration = WriterRegistration::new(id, done_tx, health);
            registration.exit = run_writer(writer, &rx, control_rx, &metadata, idle_close);
        });
    match spawned {
        Ok(handle) => Ok((id, handle)),
        Err(e) => {
            deregister_writer(id);
            Err(RecordingError::Io(std::io::Error::other(e)))
        }
    }
}

/// Create the output file and spawn the writer thread that drains `rx` into it.
fn spawn_writer(
    path: &std::path::Path,
    metadata: RecordingMetadata,
    rx: crossbeam_channel::Receiver<RecordingEvent>,
    dropped: Arc<AtomicU64>,
    idle_close: std::time::Duration,
) -> Result<(std::thread::JoinHandle<()>, Arc<WriterHealth>), RecordingError> {
    let file = create_recording_file(path)?;
    let writer = BlockWriter::new(std::io::BufWriter::new(file), dropped);
    let health = Arc::clone(&writer.health);
    spawn_writer_thread(writer, metadata, rx, idle_close).map(|(_, handle)| (handle, health))
}

/// Start a recording session.
///
/// Creates the output file, spawns a dedicated writer thread, and returns a
/// [`RecordingHandle`] that can be cloned and sent to any thread, plus a
/// [`RecordingJoinHandle`] to deterministically wait for the writer to finish.
/// Dropping all [`RecordingHandle`] clones causes the writer to finalize the
/// file and exit.
///
/// The channel is bounded to `channel_capacity` events. If the channel is full,
/// events are dropped rather than blocking the sender (the writer is I/O-bound, not
/// the PTY thread); the number dropped is recorded in the file's footer.
///
/// # File permissions
///
/// On Unix the file is created with mode `0o600` (owner read/write only), and
/// an already-existing regular file is tightened to `0o600` before it is
/// truncated, because a recording contains everything typed and displayed.
/// On Windows the file is created with the default security descriptor, i.e.
/// it inherits the ACL of its directory; that behaviour is documented, not
/// changed.
///
/// # Errors
///
/// Returns an error if the output file cannot be created or the writer thread
/// cannot be spawned.
pub fn start_recording(
    path: &std::path::Path,
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    start_recording_with_idle_close(path, metadata, channel_capacity, IDLE_CLOSE)
}

/// [`start_recording`] with the idle-close interval chosen by the caller, so a test
/// can keep a block open for as long as it needs.
fn start_recording_with_idle_close(
    path: &std::path::Path,
    metadata: RecordingMetadata,
    channel_capacity: usize,
    idle_close: std::time::Duration,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    let (tx, rx) = crossbeam_channel::bounded(channel_capacity);
    let dropped = Arc::new(AtomicU64::new(0));
    let (join_handle, health) = spawn_writer(path, metadata, rx, Arc::clone(&dropped), idle_close)?;

    Ok((
        RecordingHandle {
            tx,
            start: std::time::Instant::now(),
            dropped,
            health: Arc::clone(&health),
        },
        RecordingJoinHandle {
            inner: Some(join_handle),
            health,
        },
    ))
}

/// A sink whose every write fails, standing in for a disk that cannot be written.
#[cfg(any(test, feature = "test-utils"))]
struct FailingSink;

#[cfg(any(test, feature = "test-utils"))]
impl Write for FailingSink {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("recording sink refuses every write"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("recording sink refuses every write"))
    }
}

/// A sink that accepts the file header (every write up to its first flush) and
/// refuses everything after it, as a disk that fills up right after the header.
#[cfg(any(test, feature = "test-utils"))]
struct HeaderThenFailingSink {
    header_flushed: bool,
}

#[cfg(any(test, feature = "test-utils"))]
impl Write for HeaderThenFailingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.header_flushed {
            Err(std::io::Error::other("recording sink is full"))
        } else {
            Ok(buf.len())
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.header_flushed {
            Err(std::io::Error::other("recording sink is full"))
        } else {
            self.header_flushed = true;
            Ok(())
        }
    }
}

/// Start a recording whose writer takes the header and then fails the first block
/// write, for tests of code that reacts to a block failure.
///
/// The real writer thread runs over an in-memory sink. After the header, the first
/// block write (when a block closes: an idle tick, `flush_active_recordings`, or the
/// end of the recording) fails and the handle reports [`RecordingHealth::Failed`].
/// The writer then keeps running, dropping events, until every sender is gone, so
/// unlike [`start_failing_recording`] the thread outlives the failure. No file is
/// created.
///
/// # Errors
///
/// Returns an error if the writer thread cannot be spawned.
#[cfg(any(test, feature = "test-utils"))]
pub fn start_recording_failing_after_header(
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    start_on_sink(
        HeaderThenFailingSink {
            header_flushed: false,
        },
        metadata,
        channel_capacity,
    )
}

/// Start a recording whose writer cannot write anything, for tests of code that
/// reacts to a failed recording.
///
/// It runs the real writer thread over a sink whose every write fails, so only a
/// header failure can be produced: the writer goes through the same failure path as
/// an unwritable disk, counts as a failed writer, deregisters and exits on its own,
/// and its handle reports [`RecordingHealth::Failed`]. For a failure that leaves the
/// writer running see [`start_recording_failing_after_header`]. No file is created.
///
/// # Errors
///
/// Returns an error if the writer thread cannot be spawned.
#[cfg(any(test, feature = "test-utils"))]
pub fn start_failing_recording(
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    start_on_sink(FailingSink, metadata, channel_capacity)
}

/// Start a recording whose writer writes to `sink` instead of a file.
#[cfg(any(test, feature = "test-utils"))]
fn start_on_sink<W: Write + Send + 'static>(
    sink: W,
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    let (tx, rx) = crossbeam_channel::bounded(channel_capacity);
    let dropped = Arc::new(AtomicU64::new(0));
    let writer = BlockWriter::new(sink, Arc::clone(&dropped));
    let health = Arc::clone(&writer.health);
    let (_, join_handle) = spawn_writer_thread(writer, metadata, rx, IDLE_CLOSE)?;

    Ok((
        RecordingHandle {
            tx,
            start: std::time::Instant::now(),
            dropped,
            health: Arc::clone(&health),
        },
        RecordingJoinHandle {
            inner: Some(join_handle),
            health,
        },
    ))
}

/// A file whose writes wait until its [`WriterHold`] is dropped, standing in for a
/// disk that has stopped answering.
#[cfg(any(test, feature = "test-utils"))]
struct HeldFile {
    file: std::fs::File,
    /// Nothing is ever sent: a receive returns once the sender is dropped, and at
    /// once every time after that.
    released: crossbeam_channel::Receiver<()>,
}

#[cfg(any(test, feature = "test-utils"))]
impl Write for HeldFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.released.recv();
        self.file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Keeps the writer of [`start_recording_held`] stuck at its first write to the
/// file for as long as this exists. Dropping it lets the writer go.
#[cfg(any(test, feature = "test-utils"))]
#[must_use]
pub struct WriterHold {
    _release: crossbeam_channel::Sender<()>,
}

/// Start a recording whose writer is stuck on its disk, for tests of code that
/// meets a full queue.
///
/// The writer is still writing the header, so it takes nothing from its queue until
/// the [`WriterHold`] is dropped. It then finishes a real file at `path`, which is
/// complete once the join handle has been joined.
///
/// # Errors
///
/// Returns an error if the output file cannot be created or the writer thread
/// cannot be spawned.
#[cfg(any(test, feature = "test-utils"))]
pub fn start_recording_held(
    path: &std::path::Path,
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle, WriterHold), RecordingError> {
    let file = create_recording_file(path)?;
    let (release, released) = crossbeam_channel::bounded(0);
    let sink = std::io::BufWriter::new(HeldFile { file, released });
    let (handle, join) = start_on_sink(sink, metadata, channel_capacity)?;
    Ok((handle, join, WriterHold { _release: release }))
}

/// A sink that accepts the header and every block but refuses the write that carries
/// the seek index and footer, so the recording is [`RecordingHealth::Writing`] until
/// it is finalized and [`RecordingHealth::Failed`] after.
///
/// The tail is written in one `write_all`, which reaches an unbuffered sink as one
/// `write` and ends with [`FREC_MAGIC`]. The header's magic is also written alone,
/// so only a write longer than the magic that ends with it is refused.
#[cfg(any(test, feature = "test-utils"))]
struct FooterRefusingSink;

#[cfg(any(test, feature = "test-utils"))]
impl Write for FooterRefusingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > FREC_MAGIC.len() && buf.ends_with(FREC_MAGIC) {
            Err(std::io::Error::other("recording sink refuses the footer"))
        } else {
            Ok(buf.len())
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Start a recording whose writer takes the header and every block but fails the
/// footer, for tests of code that reacts to a failure in the final drain.
///
/// The real writer thread runs over an in-memory sink. The recording reports
/// [`RecordingHealth::Writing`] until every sender is gone and the writer finalizes,
/// and [`RecordingHealth::Failed`] once it has. No file is created.
///
/// # Errors
///
/// Returns an error if the writer thread cannot be spawned.
#[cfg(any(test, feature = "test-utils"))]
pub fn start_recording_failing_at_footer(
    metadata: RecordingMetadata,
    channel_capacity: usize,
) -> Result<(RecordingHandle, RecordingJoinHandle), RecordingError> {
    start_on_sink(FooterRefusingSink, metadata, channel_capacity)
}

// ---------------------------------------------------------------------------
// Reader / Parser
// ---------------------------------------------------------------------------

/// Which FREC format version a parsed file used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrecVersion {
    /// Version 2: raw event records and a 28-byte footer.
    V2,
    /// Version 3: zlib-compressed event blocks and a 36-byte footer.
    V3,
}

impl FrecVersion {
    /// Size in bytes of this version's footer.
    const fn footer_size(self) -> usize {
        match self {
            Self::V2 => FOOTER_SIZE_V2,
            Self::V3 => FOOTER_SIZE_V3,
        }
    }
}

/// Limits applied while parsing, to bound the work a hostile file can cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseLimits {
    /// Largest total number of decompressed event bytes accepted across all blocks of
    /// a v3 file.
    pub max_total_raw_len: usize,
}

impl Default for ParseLimits {
    fn default() -> Self {
        Self {
            max_total_raw_len: DEFAULT_MAX_TOTAL_RAW_LEN,
        }
    }
}

/// Parsed contents of a FREC (v2 or v3) file.
#[derive(Debug, Clone)]
pub struct ParsedRecording {
    /// Format version of the file.
    pub version: FrecVersion,
    /// Metadata from the file header.
    pub metadata: RecordingMetadata,
    /// All events in order.
    pub events: Vec<RecordingEvent>,
    /// Seek index entries.
    pub seek_index: Vec<SeekIndexEntry>,
    /// Total recording duration in microseconds (from footer).
    pub total_duration_us: u64,
    /// Total event count (from footer).
    pub total_events: u64,
    /// Number of events the recorder dropped (from the v3 footer; `0` for v2).
    pub dropped_events: u64,
}

/// Errors that can occur while parsing a FREC file.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// I/O error.
    #[error("parse I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Deserialization error.
    #[error("parse deserialization error: {0}")]
    Deserialize(#[from] rmp_serde::decode::Error),
    /// Invalid file format.
    #[error("invalid FREC file: {0}")]
    InvalidFormat(String),
    /// A v3 file's `Flags` field is not exactly [`FLAG_DEFLATE_BLOCKS`].
    #[error("unsupported FREC flags: {0:#010x}")]
    UnsupportedFlags(u32),
    /// A v3 block declares a decompressed size above [`MAX_BLOCK_RAW_LEN`].
    #[error("block declares {raw_len} decompressed bytes, above the {max} byte limit")]
    BlockTooLarge {
        /// Declared decompressed size of the block.
        raw_len: usize,
        /// The per-block limit.
        max: usize,
    },
    /// The decompressed sizes of a v3 file's blocks add up to more than the limit.
    #[error("decompressed size of the blocks exceeds the {limit} byte limit")]
    DecompressBudgetExceeded {
        /// The total limit ([`ParseLimits::max_total_raw_len`]).
        limit: usize,
    },
    /// A v3 block did not inflate to the size its header declared.
    #[error("block inflated to {actual} bytes, header declared {expected}")]
    BlockLengthMismatch {
        /// Size declared in the block header.
        expected: usize,
        /// Size actually produced (at most `expected + 1`: reading stops there).
        actual: usize,
    },
    /// A v3 block's zlib stream ended before its declared `stored_len`.
    #[error("block stores {stored_len} bytes but its zlib stream used {consumed}")]
    BlockTrailingData {
        /// Stored size declared in the block header.
        stored_len: usize,
        /// Bytes the zlib stream actually consumed.
        consumed: usize,
    },
    /// The zlib stream of a v3 block is corrupt or truncated.
    #[error("block decompression failed: {0}")]
    Decompress(std::io::Error),
    /// A v3 block holds no events; the writer never writes one, and its seek index
    /// entry would have no first event to point at.
    #[error("block at file offset {offset} holds no events")]
    EmptyBlock {
        /// File offset of the block header.
        offset: u64,
    },
    /// A v3 footer's `total_events` is not the number of events in the blocks.
    #[error("footer declares {footer} events but the blocks hold {parsed}")]
    TotalEventsMismatch {
        /// Event count in the footer.
        footer: u64,
        /// Events actually found in the blocks.
        parsed: u64,
    },
    /// A v3 record's type byte is not the type of its payload.
    #[error(
        "record at offset {record_offset} of the block at file offset {block_offset} has type byte {found:#04x}, its payload is type {expected:#04x}"
    )]
    EventTypeMismatch {
        /// File offset of the block header.
        block_offset: u64,
        /// Offset of the record header within the inflated block.
        record_offset: u64,
        /// Type byte of the payload's variant.
        expected: u8,
        /// Type byte the record header declares.
        found: u8,
    },
    /// A v3 seek index does not have exactly one entry per block.
    #[error("seek index has {entries} entries for {blocks} blocks")]
    SeekIndexCountMismatch {
        /// Entries in the seek index.
        entries: u64,
        /// Blocks in the file.
        blocks: u64,
    },
    /// A v3 seek index entry does not point at the header of its block.
    #[error("seek index entry {index} points at offset {actual}, its block starts at {expected}")]
    SeekIndexOffsetMismatch {
        /// Position of the entry in the seek index.
        index: u64,
        /// File offset of the block header.
        expected: u64,
        /// Offset the entry declares.
        actual: u64,
    },
    /// A v3 seek index entry's timestamp is not that of its block's first event.
    #[error("seek index entry {index} has timestamp {actual}, its block starts at {expected}")]
    SeekIndexTimestampMismatch {
        /// Position of the entry in the seek index.
        index: u64,
        /// Timestamp of the block's first event.
        expected: u64,
        /// Timestamp the entry declares.
        actual: u64,
    },
    /// A v3 seek index ends before the footer starts; the writer puts the footer
    /// directly after the index, so the bytes between them are not part of the file.
    #[error("seek index ends at offset {index_end}, {gap} bytes before the footer")]
    SeekIndexNotAdjacentToFooter {
        /// File offset just past the last seek index entry.
        index_end: u64,
        /// Bytes between the end of the seek index and the start of the footer.
        gap: u64,
    },
}

/// Parse a FREC (v2 or v3) file into memory (full load mode).
///
/// Reads the entire file and returns all metadata, events, and the seek index.
/// Suitable for small-to-medium files and integration tests.
///
/// # Errors
///
/// Returns [`ParseError`] if the file is not a valid FREC v2 or v3 file.
pub fn parse_recording(path: &std::path::Path) -> Result<ParsedRecording, ParseError> {
    let data = std::fs::read(path)?;
    parse_recording_from_bytes(&data)
}

/// Parse FREC (v2 or v3) from an in-memory byte slice, with the default
/// [`ParseLimits`].
///
/// See [`parse_recording_from_bytes_with_limits`].
///
/// # Errors
///
/// Returns [`ParseError`] if the data is not a valid FREC v2 or v3 file.
pub fn parse_recording_from_bytes(data: &[u8]) -> Result<ParsedRecording, ParseError> {
    parse_recording_from_bytes_with_limits(data, ParseLimits::default())
}

/// Parse FREC (v2 or v3) from an in-memory byte slice.
///
/// Every count, length and offset in the file is attacker-controlled, so each is
/// bounded against the bytes that are actually present *before* anything is
/// allocated or indexed with it: positions are computed with checked
/// arithmetic, and the seek index is never preallocated beyond the bytes
/// remaining between its start and the footer.
///
/// The metadata and every `MessagePack` payload are decoded with nesting limited to
/// [`MAX_NESTING_DEPTH`], which bounds the stack a pane tree can use. Their sizes
/// need no extra bound. They are decoded from a slice that
/// is already bounded by the file length, and `rmp_serde` reads strings and
/// binary blobs as borrowed sub-slices (failing on a declared length past the end
/// of the slice) while serde caps the preallocation for a declared array or map
/// length, so a hostile declared length cannot cause a large allocation.
///
/// A v3 block's declared decompressed size is checked against
/// [`MAX_BLOCK_RAW_LEN`] and against `limits` before it is inflated, and inflation
/// stops one byte past the declared size, so a compression bomb cannot expand
/// beyond the caps.
///
/// # Errors
///
/// Returns [`ParseError`] if the data is not a valid FREC v2 or v3 file, if a
/// v3 block exceeds a limit or does not inflate to its declared size, or if a v3
/// file's footer total or seek index disagrees with its blocks.
pub fn parse_recording_from_bytes_with_limits(
    data: &[u8],
    limits: ParseLimits,
) -> Result<ParsedRecording, ParseError> {
    if data.len() < HEADER_FIXED_SIZE + FOOTER_SIZE_V2 {
        return Err(ParseError::InvalidFormat(
            "file too small for header + footer".to_string(),
        ));
    }

    let mut pos = 0;

    // --- Header ---
    if &data[pos..pos + 4] != FREC_MAGIC {
        return Err(ParseError::InvalidFormat("bad magic".to_string()));
    }
    pos += 4;

    let version = match data[pos] {
        FREC_VERSION_V2 => FrecVersion::V2,
        FREC_VERSION => FrecVersion::V3,
        other => {
            return Err(ParseError::InvalidFormat(format!(
                "unsupported version: {other:#04x}"
            )));
        }
    };
    pos += 1;

    // Flags: reserved and ignored in v2; exactly `FLAG_DEFLATE_BLOCKS` in v3.
    let flags = read_u32_le(data, pos)?;
    if version == FrecVersion::V3 && flags != FLAG_DEFLATE_BLOCKS {
        return Err(ParseError::UnsupportedFlags(flags));
    }
    pos += 4;

    let footer_size = version.footer_size();
    if data.len() < HEADER_FIXED_SIZE + footer_size {
        return Err(ParseError::InvalidFormat(
            "file too small for header + footer".to_string(),
        ));
    }

    let meta_len = usize::value_from(read_u32_le(data, pos)?).unwrap_or(0);
    pos += 4;

    let metadata_bytes = slice_at(data, pos, meta_len, "metadata length exceeds file size")?;
    let metadata: RecordingMetadata = decode_msgpack(metadata_bytes)?;
    pos += meta_len;

    // --- Footer ---
    let footer_start = data.len() - footer_size;
    let magic_start = footer_start + footer_size - FREC_MAGIC.len();
    if &data[magic_start..] != FREC_MAGIC {
        return Err(ParseError::InvalidFormat("bad footer magic".to_string()));
    }
    let seek_index_offset = usize::value_from(read_u64_le(data, footer_start)?)
        .map_err(|_| ParseError::InvalidFormat("seek_index_offset overflows usize".to_string()))?;
    let total_duration_us = read_u64_le(data, footer_start + 8)?;
    let total_events = read_u64_le(data, footer_start + 16)?;
    let dropped_events = match version {
        FrecVersion::V2 => 0,
        FrecVersion::V3 => read_u64_le(data, footer_start + 24)?,
    };

    // --- Events ---
    let mut events = Vec::new();
    let mut blocks = Vec::new();
    match version {
        FrecVersion::V2 => parse_event_records(
            data,
            pos,
            seek_index_offset,
            TypeByteCheck::Ignored,
            &mut events,
        )?,
        FrecVersion::V3 => {
            if seek_index_offset > footer_start {
                return Err(ParseError::InvalidFormat(
                    "seek index overlaps footer".to_string(),
                ));
            }
            let region = data.get(pos..seek_index_offset).ok_or_else(|| {
                ParseError::InvalidFormat("seek index precedes the event region".to_string())
            })?;
            blocks = parse_blocks(region, pos, limits, &mut events)?;
        }
    }

    let seek_index = parse_seek_index(data, seek_index_offset, footer_start, version)?;
    if version == FrecVersion::V3 {
        check_v3_consistency(total_events, &events, &blocks, &seek_index)?;
    }

    Ok(ParsedRecording {
        version,
        metadata,
        events,
        seek_index,
        total_duration_us,
        total_events,
        dropped_events,
    })
}

/// Whether a record's type byte is held to its payload's variant.
#[derive(Clone, Copy)]
enum TypeByteCheck {
    /// The byte is not read: the payload carries its own variant (v2 files).
    Ignored,
    /// The byte must be the payload's [`EventType`]; the record is in the inflated
    /// block of the v3 file that starts at `block_offset`.
    MustMatch { block_offset: usize },
}

/// Parse consecutive event records from `data`, starting at `start`, until the
/// position reaches `end`, appending them to `events`.
///
/// A record is allowed to run past `end` (the loop only stops once the position is
/// at or beyond it), but never past the end of `data`.
fn parse_event_records(
    data: &[u8],
    start: usize,
    end: usize,
    type_byte: TypeByteCheck,
    events: &mut Vec<RecordingEvent>,
) -> Result<(), ParseError> {
    let mut event_pos = start;
    while event_pos < end {
        let header = slice_at(data, event_pos, EVENT_HEADER_SIZE, "truncated event header")?;
        let timestamp_us = read_u64_le(header, 0)?;
        let declared_type = header.get(8).copied().unwrap_or(0);
        let payload_len = usize::value_from(read_u32_le(header, 9)?).unwrap_or(0);
        event_pos += EVENT_HEADER_SIZE;

        let payload_bytes = slice_at(data, event_pos, payload_len, "truncated event payload")?;
        let payload: EventPayload = decode_msgpack(payload_bytes)?;
        if let TypeByteCheck::MustMatch { block_offset } = type_byte {
            let expected = payload.event_type().to_u8();
            if declared_type != expected {
                return Err(ParseError::EventTypeMismatch {
                    block_offset: u64::value_from(block_offset).unwrap_or(u64::MAX),
                    record_offset: u64::value_from(event_pos - EVENT_HEADER_SIZE)
                        .unwrap_or(u64::MAX),
                    expected,
                    found: declared_type,
                });
            }
        }
        events.push(RecordingEvent {
            timestamp_us,
            payload,
        });
        event_pos += payload_len;
    }
    Ok(())
}

/// Parse the v3 event region: a sequence of `[stored_len][raw_len][zlib stream]`
/// blocks, each inflating to whole event records.
///
/// The declared `raw_len` is checked against [`MAX_BLOCK_RAW_LEN`] and the running
/// total against `limits` before any inflation, and inflation is capped at
/// `raw_len + 1` bytes so an over-long stream is detected without being expanded.
///
/// `region_start` is the file offset of `region`; the result lists each block's header
/// offset and first event, for checking the seek index against.
fn parse_blocks(
    region: &[u8],
    region_start: usize,
    limits: ParseLimits,
    events: &mut Vec<RecordingEvent>,
) -> Result<Vec<BlockSummary>, ParseError> {
    use std::io::Read;

    // Initial buffer size: the declared size is capped but not yet proven, so do not
    // reserve all of it up front.
    const INITIAL_CAPACITY_CAP: usize = 1024 * 1024;

    let mut summaries = Vec::new();
    let mut cursor = 0;
    let mut total_raw: usize = 0;
    while cursor < region.len() {
        let block_offset = region_start.saturating_add(cursor);
        let header = slice_at(region, cursor, BLOCK_HEADER_SIZE, "truncated block header")?;
        let stored_len = usize::value_from(read_u32_le(header, 0)?)
            .map_err(|_| ParseError::InvalidFormat("block stored_len overflows usize".into()))?;
        let raw_len = usize::value_from(read_u32_le(header, 4)?)
            .map_err(|_| ParseError::InvalidFormat("block raw_len overflows usize".into()))?;
        cursor += BLOCK_HEADER_SIZE;

        if raw_len > MAX_BLOCK_RAW_LEN {
            return Err(ParseError::BlockTooLarge {
                raw_len,
                max: MAX_BLOCK_RAW_LEN,
            });
        }
        total_raw = total_raw
            .checked_add(raw_len)
            .filter(|total| *total <= limits.max_total_raw_len)
            .ok_or(ParseError::DecompressBudgetExceeded {
                limit: limits.max_total_raw_len,
            })?;

        let stored = slice_at(region, cursor, stored_len, "truncated block")?;
        cursor += stored_len;

        let read_cap = u64::value_from(raw_len).map_or(u64::MAX, |n| n.saturating_add(1));
        let mut raw = Vec::with_capacity(raw_len.min(INITIAL_CAPACITY_CAP));
        // `bufread` reads the stored slice directly (the `read` decoder would put a
        // 32 KiB buffer in front of it for every block). `total_in` below, and the
        // error for a stream that stops early, rely on the `bufread` decoder of
        // flate2 1.1.11 or later, which the workspace pins.
        let mut decoder = flate2::bufread::ZlibDecoder::new(stored);
        // Reading to the end of the capped output also drives the decoder to the end
        // of the zlib stream (including its checksum); a stream that stops early is an
        // error from the decoder.
        decoder
            .by_ref()
            .take(read_cap)
            .read_to_end(&mut raw)
            .map_err(ParseError::Decompress)?;
        if raw.len() != raw_len {
            return Err(ParseError::BlockLengthMismatch {
                expected: raw_len,
                actual: raw.len(),
            });
        }
        // The stream must account for every stored byte.
        let consumed = usize::value_from(decoder.total_in()).unwrap_or(usize::MAX);
        if consumed != stored_len {
            return Err(ParseError::BlockTrailingData {
                stored_len,
                consumed,
            });
        }

        let first_event = events.len();
        parse_event_records(
            &raw,
            0,
            raw.len(),
            TypeByteCheck::MustMatch { block_offset },
            events,
        )?;
        let Some(first_timestamp) = events.get(first_event).map(|event| event.timestamp_us) else {
            return Err(ParseError::EmptyBlock {
                offset: u64::value_from(block_offset).unwrap_or(u64::MAX),
            });
        };
        summaries.push(BlockSummary {
            offset: block_offset,
            first_timestamp,
        });
    }
    Ok(summaries)
}

/// Where a v3 block starts and how it starts, as found while parsing it.
struct BlockSummary {
    /// File offset of the block header.
    offset: usize,
    /// Timestamp of the block's first event.
    first_timestamp: u64,
}

/// Check what a v3 file's footer and seek index claim against what its blocks hold.
///
/// The writer produces exactly one seek entry per block, pointing at the block header
/// and carrying the timestamp of the block's first event, and a `total_events` equal
/// to the events written; anything else is a damaged or hand-built file.
fn check_v3_consistency(
    total_events: u64,
    events: &[RecordingEvent],
    blocks: &[BlockSummary],
    seek_index: &[SeekIndexEntry],
) -> Result<(), ParseError> {
    let to_u64 = |n: usize| u64::value_from(n).unwrap_or(u64::MAX);

    let parsed = to_u64(events.len());
    if total_events != parsed {
        return Err(ParseError::TotalEventsMismatch {
            footer: total_events,
            parsed,
        });
    }
    if seek_index.len() != blocks.len() {
        return Err(ParseError::SeekIndexCountMismatch {
            entries: to_u64(seek_index.len()),
            blocks: to_u64(blocks.len()),
        });
    }
    for (index, (entry, block)) in seek_index.iter().zip(blocks).enumerate() {
        let expected_offset = to_u64(block.offset);
        if entry.file_offset != expected_offset {
            return Err(ParseError::SeekIndexOffsetMismatch {
                index: to_u64(index),
                expected: expected_offset,
                actual: entry.file_offset,
            });
        }
        if entry.timestamp_us != block.first_timestamp {
            return Err(ParseError::SeekIndexTimestampMismatch {
                index: to_u64(index),
                expected: block.first_timestamp,
                actual: entry.timestamp_us,
            });
        }
    }
    Ok(())
}

/// Parse the seek index that starts at `seek_index_offset` and must end at or
/// before `footer_start`; in a v3 file it must end exactly there, as the writer
/// puts the footer right after the index. A v2 file is not held to that.
///
/// The declared `entry_count` is checked against the bytes between the end of the
/// count field and the footer before the result vector is allocated, so the
/// allocation is at most `footer_start` bytes' worth of entries.
fn parse_seek_index(
    data: &[u8],
    seek_index_offset: usize,
    footer_start: usize,
    version: FrecVersion,
) -> Result<Vec<SeekIndexEntry>, ParseError> {
    let overlaps_footer = || ParseError::InvalidFormat("seek index overlaps footer".to_string());
    let truncated = || ParseError::InvalidFormat("truncated seek index".to_string());

    let entries_start = seek_index_offset
        .checked_add(8)
        .ok_or_else(overlaps_footer)?;
    if entries_start > footer_start {
        return Err(overlaps_footer());
    }
    let entry_count = usize::value_from(read_u64_le(data, seek_index_offset)?).map_err(|_| {
        ParseError::InvalidFormat("seek index entry_count overflows usize".to_string())
    })?;

    let table_len = entry_count
        .checked_mul(SEEK_INDEX_ENTRY_SIZE)
        .ok_or_else(truncated)?;
    let table_end = entries_start.checked_add(table_len).ok_or_else(truncated)?;
    if table_end > footer_start {
        return Err(truncated());
    }
    if version == FrecVersion::V3 && table_end != footer_start {
        let to_u64 = |n: usize| u64::value_from(n).unwrap_or(u64::MAX);
        return Err(ParseError::SeekIndexNotAdjacentToFooter {
            index_end: to_u64(table_end),
            gap: to_u64(footer_start - table_end),
        });
    }
    let table = slice_at(data, entries_start, table_len, "truncated seek index")?;

    table
        .as_chunks::<SEEK_INDEX_ENTRY_SIZE>()
        .0
        .iter()
        .map(|entry| {
            Ok(SeekIndexEntry {
                timestamp_us: read_u64_le(entry, 0)?,
                file_offset: read_u64_le(entry, 8)?,
            })
        })
        .collect()
}

/// Decode one `MessagePack` value from the start of `bytes`, ignoring any bytes that
/// follow it, with nesting limited to [`MAX_NESTING_DEPTH`].
fn decode_msgpack<'de, T: Deserialize<'de>>(
    bytes: &'de [u8],
) -> Result<T, rmp_serde::decode::Error> {
    let mut decoder = rmp_serde::Deserializer::from_read_ref(bytes);
    decoder.set_max_depth(MAX_NESTING_DEPTH);
    T::deserialize(&mut decoder)
}

/// Borrow `len` bytes of `data` starting at `start`.
///
/// Fails with `ParseError::InvalidFormat(what)` if the range does not fit inside
/// `data`, including when `start + len` overflows `usize`.
fn slice_at<'a>(
    data: &'a [u8],
    start: usize,
    len: usize,
    what: &str,
) -> Result<&'a [u8], ParseError> {
    start
        .checked_add(len)
        .and_then(|end| data.get(start..end))
        .ok_or_else(|| ParseError::InvalidFormat(what.to_string()))
}

/// Read a little-endian `u32` from a byte slice at the given offset.
fn read_u32_le(data: &[u8], offset: usize) -> Result<u32, ParseError> {
    slice_at(data, offset, 4, "truncated u32 field")?
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| ParseError::InvalidFormat("truncated u32 field".to_string()))
}

/// Read a little-endian `u64` from a byte slice at the given offset.
fn read_u64_le(data: &[u8], offset: usize) -> Result<u64, ParseError> {
    slice_at(data, offset, 8, "truncated u64 field")?
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(|_| ParseError::InvalidFormat("truncated u64 field".to_string()))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::used_underscore_binding
)]
mod tests {
    use super::*;

    /// Serializes every test that starts a writer, flushes or finishes recordings,
    /// registers a stand-in writer, or replaces the panic hook: the writer registry
    /// and the hook are process-wide, so such tests would otherwise act on each
    /// other's recordings when run on parallel threads.
    static PROCESS_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Take the process-wide test lock and clear the failed-writer count, so every
    /// registry test starts from "no writer has failed".
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        let guard = PROCESS_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        FAILED_WRITERS.store(0, Ordering::Relaxed);
        guard
    }

    /// An idle-close interval no test waits out: blocks close only when the test
    /// says so.
    const NEVER_IDLE: std::time::Duration = std::time::Duration::from_secs(3600);

    /// Helper: round-trip a value through `MessagePack` serialization.
    fn round_trip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
        value: &T,
    ) {
        let bytes = rmp_serde::to_vec_named(value).unwrap();
        let decoded: T = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(value, &decoded);
    }

    #[test]
    fn round_trip_metadata() {
        let metadata = RecordingMetadata {
            freminal_version: "0.7.0".to_string(),
            created_at: 1_713_000_000,
            term: "xterm-256color".to_string(),
            initial_topology: TopologySnapshot {
                windows: vec![WindowSnapshot {
                    window_id: 0,
                    position: Some((100, 200)),
                    size: (1920, 1080),
                    tabs: vec![TabSnapshot {
                        tab_id: 0,
                        window_id: 0,
                        pane_tree: PaneTreeSnapshot {
                            node: PaneNodeSnapshot::Leaf {
                                pane_id: 0,
                                cols: 80,
                                rows: 24,
                                cwd: Some("/home/user".to_string()),
                                shell: Some("/bin/zsh".to_string()),
                                title: "zsh".to_string(),
                            },
                        },
                        active_pane: 0,
                        zoomed_pane: None,
                    }],
                    active_tab: 0,
                }],
            },
            scrollback_limit: 10_000,
        };
        round_trip(&metadata);
    }

    #[test]
    fn round_trip_split_topology() {
        let tree = PaneTreeSnapshot {
            node: PaneNodeSnapshot::Split {
                direction: RecordingSplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(PaneNodeSnapshot::Leaf {
                    pane_id: 0,
                    cols: 40,
                    rows: 24,
                    cwd: None,
                    shell: None,
                    title: "left".to_string(),
                }),
                second: Box::new(PaneNodeSnapshot::Split {
                    direction: RecordingSplitDirection::Vertical,
                    ratio: 0.6,
                    first: Box::new(PaneNodeSnapshot::Leaf {
                        pane_id: 1,
                        cols: 40,
                        rows: 14,
                        cwd: Some("/tmp".to_string()),
                        shell: Some("/bin/bash".to_string()),
                        title: "top-right".to_string(),
                    }),
                    second: Box::new(PaneNodeSnapshot::Leaf {
                        pane_id: 2,
                        cols: 40,
                        rows: 10,
                        cwd: None,
                        shell: None,
                        title: "bottom-right".to_string(),
                    }),
                }),
            },
        };
        round_trip(&tree);
    }

    #[test]
    fn round_trip_seek_index_entry() {
        let entry = SeekIndexEntry {
            timestamp_us: 5_000_000,
            file_offset: 1024,
        };
        round_trip(&entry);
    }

    /// One event of every payload type, with increasing timestamps.
    #[allow(clippy::too_many_lines)]
    fn every_event_type_sample() -> Vec<RecordingEvent> {
        vec![
            RecordingEvent {
                timestamp_us: 100,
                payload: EventPayload::PtyOutput {
                    pane_id: 0,
                    data: b"hello world\r\n".to_vec(),
                },
            },
            RecordingEvent {
                timestamp_us: 200,
                payload: EventPayload::PtyInput {
                    pane_id: 0,
                    data: b"ls\r".to_vec(),
                },
            },
            RecordingEvent {
                timestamp_us: 300,
                payload: EventPayload::PaneResize {
                    pane_id: 0,
                    cols: 120,
                    rows: 40,
                },
            },
            RecordingEvent {
                timestamp_us: 400,
                payload: EventPayload::WindowResize {
                    window_id: 0,
                    width_px: 1920,
                    height_px: 1080,
                },
            },
            RecordingEvent {
                timestamp_us: 800,
                payload: EventPayload::PaneClose { pane_id: 2 },
            },
            RecordingEvent {
                timestamp_us: 1200,
                payload: EventPayload::ThemeChange {
                    theme_name: "Catppuccin Mocha".to_string(),
                },
            },
            RecordingEvent {
                timestamp_us: 1300,
                payload: EventPayload::KeyboardInput {
                    window_id: 0,
                    pane_id: 0,
                    key_name: "Ctrl+C".to_string(),
                    modifiers: 0x02,
                    encoded: vec![0x03],
                },
            },
            RecordingEvent {
                timestamp_us: 1400,
                payload: EventPayload::MouseMove {
                    window_id: 0,
                    pane_id: 0,
                    x: 10,
                    y: 5,
                    coalesced_count: 3,
                },
            },
            RecordingEvent {
                timestamp_us: 1500,
                payload: EventPayload::MouseButton {
                    window_id: 0,
                    pane_id: 0,
                    button: 0,
                    pressed: true,
                    x: 10,
                    y: 5,
                },
            },
            RecordingEvent {
                timestamp_us: 1600,
                payload: EventPayload::MouseScroll {
                    window_id: 0,
                    pane_id: 0,
                    delta_x: 0.0,
                    delta_y: -3.0,
                },
            },
            RecordingEvent {
                timestamp_us: 1700,
                payload: EventPayload::WindowCreate {
                    window_id: 1,
                    width_px: 800,
                    height_px: 600,
                    x: 50,
                    y: 50,
                },
            },
            RecordingEvent {
                timestamp_us: 1800,
                payload: EventPayload::WindowClose { window_id: 1 },
            },
            RecordingEvent {
                timestamp_us: 1900,
                payload: EventPayload::WindowFocus {
                    window_id: 0,
                    focused: true,
                },
            },
            RecordingEvent {
                timestamp_us: 2000,
                payload: EventPayload::ClipboardPaste {
                    pane_id: 0,
                    data: b"pasted text".to_vec(),
                },
            },
            RecordingEvent {
                timestamp_us: 2100,
                payload: EventPayload::BellEvent {
                    pane_id: 0,
                    bell_type: 0,
                },
            },
            RecordingEvent {
                timestamp_us: 2200,
                payload: EventPayload::SelectionEvent {
                    pane_id: 0,
                    start_row: 0,
                    start_col: 0,
                    end_row: 0,
                    end_col: 10,
                    is_block: false,
                },
            },
            RecordingEvent {
                timestamp_us: 2300,
                payload: EventPayload::WindowMove {
                    window_id: 0,
                    x: 200,
                    y: 300,
                },
            },
            RecordingEvent {
                timestamp_us: 2400,
                payload: EventPayload::WindowLayout {
                    window: split_zoomed_window(),
                },
            },
            RecordingEvent {
                timestamp_us: 2500,
                payload: EventPayload::TerminalReset { pane_id: 3 },
            },
            RecordingEvent {
                timestamp_us: 2600,
                payload: EventPayload::ScrollbackClear { pane_id: 4 },
            },
        ]
    }

    /// A window with one tab split into two panes, the second of them zoomed.
    fn split_zoomed_window() -> WindowSnapshot {
        let leaf = |pane_id| {
            Box::new(PaneNodeSnapshot::Leaf {
                pane_id,
                cols: 40,
                rows: 24,
                cwd: None,
                shell: None,
                title: "zsh".to_string(),
            })
        };
        WindowSnapshot {
            window_id: 0,
            position: None,
            size: (800, 600),
            tabs: vec![TabSnapshot {
                tab_id: 0,
                window_id: 0,
                pane_tree: PaneTreeSnapshot {
                    node: PaneNodeSnapshot::Split {
                        direction: RecordingSplitDirection::Vertical,
                        ratio: 0.25,
                        first: leaf(0),
                        second: leaf(1),
                    },
                },
                active_pane: 1,
                zoomed_pane: Some(1),
            }],
            active_tab: 0,
        }
    }

    #[test]
    fn round_trip_all_event_payloads() {
        for event in &every_event_type_sample() {
            round_trip(event);
        }
    }

    /// Every event type with its number in the file format.
    const EVENT_NUMBERS: [(EventType, u8); 20] = [
        (EventType::PtyOutput, 0x01),
        (EventType::PtyInput, 0x02),
        (EventType::PaneResize, 0x03),
        (EventType::WindowResize, 0x04),
        (EventType::PaneClose, 0x08),
        (EventType::ThemeChange, 0x0C),
        (EventType::KeyboardInput, 0x0D),
        (EventType::MouseMove, 0x0E),
        (EventType::MouseButton, 0x0F),
        (EventType::MouseScroll, 0x10),
        (EventType::WindowCreate, 0x11),
        (EventType::WindowClose, 0x12),
        (EventType::WindowFocus, 0x13),
        (EventType::ClipboardPaste, 0x14),
        (EventType::BellEvent, 0x15),
        (EventType::SelectionEvent, 0x16),
        (EventType::WindowMove, 0x17),
        (EventType::WindowLayout, 0x18),
        (EventType::TerminalReset, 0x19),
        (EventType::ScrollbackClear, 0x1A),
    ];

    #[test]
    fn every_event_type_keeps_its_number_in_the_file_format() {
        for (event_type, number) in EVENT_NUMBERS {
            assert_eq!(event_type.to_u8(), number, "{event_type:?}");
            assert_eq!(EventType::from_u8(number), Some(event_type));
        }
    }

    #[test]
    fn reserved_event_numbers_are_unknown() {
        for number in [0x05, 0x06, 0x07, 0x09, 0x0A, 0x0B] {
            assert_eq!(EventType::from_u8(number), None, "{number:#04x}");
        }
    }

    #[test]
    fn event_type_from_u8_unknown() {
        assert_eq!(EventType::from_u8(0x00), None);
        assert_eq!(EventType::from_u8(0x1B), None);
        assert_eq!(EventType::from_u8(0xFF), None);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn event_payload_event_type_matches() {
        let cases: Vec<(EventPayload, EventType)> = vec![
            (
                EventPayload::PtyOutput {
                    pane_id: 0,
                    data: vec![],
                },
                EventType::PtyOutput,
            ),
            (
                EventPayload::PtyInput {
                    pane_id: 0,
                    data: vec![],
                },
                EventType::PtyInput,
            ),
            (
                EventPayload::PaneResize {
                    pane_id: 0,
                    cols: 80,
                    rows: 24,
                },
                EventType::PaneResize,
            ),
            (
                EventPayload::WindowResize {
                    window_id: 0,
                    width_px: 800,
                    height_px: 600,
                },
                EventType::WindowResize,
            ),
            (EventPayload::PaneClose { pane_id: 0 }, EventType::PaneClose),
            (
                EventPayload::ThemeChange {
                    theme_name: String::new(),
                },
                EventType::ThemeChange,
            ),
            (
                EventPayload::KeyboardInput {
                    window_id: 0,
                    pane_id: 0,
                    key_name: String::new(),
                    modifiers: 0,
                    encoded: vec![],
                },
                EventType::KeyboardInput,
            ),
            (
                EventPayload::MouseMove {
                    window_id: 0,
                    pane_id: 0,
                    x: 0,
                    y: 0,
                    coalesced_count: 0,
                },
                EventType::MouseMove,
            ),
            (
                EventPayload::MouseButton {
                    window_id: 0,
                    pane_id: 0,
                    button: 0,
                    pressed: false,
                    x: 0,
                    y: 0,
                },
                EventType::MouseButton,
            ),
            (
                EventPayload::MouseScroll {
                    window_id: 0,
                    pane_id: 0,
                    delta_x: 0.0,
                    delta_y: 0.0,
                },
                EventType::MouseScroll,
            ),
            (
                EventPayload::WindowCreate {
                    window_id: 0,
                    width_px: 800,
                    height_px: 600,
                    x: 0,
                    y: 0,
                },
                EventType::WindowCreate,
            ),
            (
                EventPayload::WindowClose { window_id: 0 },
                EventType::WindowClose,
            ),
            (
                EventPayload::WindowFocus {
                    window_id: 0,
                    focused: true,
                },
                EventType::WindowFocus,
            ),
            (
                EventPayload::ClipboardPaste {
                    pane_id: 0,
                    data: vec![],
                },
                EventType::ClipboardPaste,
            ),
            (
                EventPayload::BellEvent {
                    pane_id: 0,
                    bell_type: 0,
                },
                EventType::BellEvent,
            ),
            (
                EventPayload::SelectionEvent {
                    pane_id: 0,
                    start_row: 0,
                    start_col: 0,
                    end_row: 0,
                    end_col: 0,
                    is_block: false,
                },
                EventType::SelectionEvent,
            ),
            (
                EventPayload::WindowMove {
                    window_id: 0,
                    x: 0,
                    y: 0,
                },
                EventType::WindowMove,
            ),
            (
                EventPayload::WindowLayout {
                    window: split_zoomed_window(),
                },
                EventType::WindowLayout,
            ),
            (
                EventPayload::TerminalReset { pane_id: 0 },
                EventType::TerminalReset,
            ),
            (
                EventPayload::ScrollbackClear { pane_id: 0 },
                EventType::ScrollbackClear,
            ),
        ];

        for (payload, expected) in &cases {
            assert_eq!(payload.event_type(), *expected);
        }
    }

    #[test]
    fn metadata_none_position() {
        let snap = WindowSnapshot {
            window_id: 0,
            position: None,
            size: (800, 600),
            tabs: vec![],
            active_tab: 0,
        };
        round_trip(&snap);
    }

    #[test]
    fn empty_topology() {
        let topo = TopologySnapshot { windows: vec![] };
        round_trip(&topo);
    }

    /// Create a minimal test metadata value.
    fn test_metadata() -> RecordingMetadata {
        RecordingMetadata {
            freminal_version: "0.7.0".to_string(),
            created_at: 1_700_000_000,
            term: "xterm-256color".to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: 10_000,
        }
    }

    /// Read back a FREC file using the production parser.
    fn read_frec_file(path: &std::path::Path) -> ParsedRecording {
        parse_recording(path).unwrap()
    }

    #[test]
    fn writer_empty_recording() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("test.frec");
        let metadata = test_metadata();

        let (handle, mut join) = start_recording(&path, metadata.clone(), 64).unwrap();
        drop(handle); // Signal writer to finalize.

        // Wait for writer thread to finish.
        join.join();

        let parsed = read_frec_file(&path);

        assert_eq!(parsed.metadata, metadata);
        assert_eq!(parsed.events, []);
        assert_eq!(parsed.seek_index, []);
        assert_eq!(parsed.total_duration_us, 0);
        assert_eq!(parsed.total_events, 0);
        assert_eq!(parsed.version, FrecVersion::V3);
        assert_eq!(parsed.dropped_events, 0);
    }

    #[test]
    fn a_header_larger_than_the_write_buffer_round_trips() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("large-header.frec");
        // `BufWriter` holds 8 KiB and passes anything larger straight to the file.
        let metadata = RecordingMetadata {
            freminal_version: "x".repeat(256 * 1024),
            ..test_metadata()
        };

        let (handle, mut join) = start_recording(&path, metadata.clone(), 64).unwrap();
        handle.send(short_event(1));
        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);
        assert_eq!(parsed.metadata, metadata);
        assert_eq!(parsed.events, [short_event(1)]);
    }

    #[test]
    fn footer_sizes_match_their_field_layout() {
        // seek_index_offset + total_duration + total_events (+ dropped_events) + magic
        assert_eq!(FOOTER_SIZE_V2, 3 * 8 + FREC_MAGIC.len());
        assert_eq!(FOOTER_SIZE_V3, 4 * 8 + FREC_MAGIC.len());
        assert_eq!(FrecVersion::V2.footer_size(), FOOTER_SIZE_V2);
        assert_eq!(FrecVersion::V3.footer_size(), FOOTER_SIZE_V3);
    }

    #[test]
    fn writer_round_trip_events() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("test.frec");
        let metadata = test_metadata();

        let (handle, mut join) = start_recording(&path, metadata.clone(), 64).unwrap();

        handle.send(RecordingEvent {
            timestamp_us: 1000,
            payload: EventPayload::PtyOutput {
                pane_id: 0,
                data: b"hello".to_vec(),
            },
        });
        handle.send(RecordingEvent {
            timestamp_us: 2000,
            payload: EventPayload::PaneResize {
                pane_id: 0,
                cols: 120,
                rows: 40,
            },
        });
        handle.send(RecordingEvent {
            timestamp_us: 3000,
            payload: EventPayload::WindowClose { window_id: 0 },
        });

        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);

        assert_eq!(parsed.metadata, metadata);
        assert_eq!(parsed.events.len(), 3);
        assert_eq!(parsed.total_events, 3);
        assert_eq!(parsed.total_duration_us, 3000);

        // Verify event contents.
        assert_eq!(parsed.events[0].timestamp_us, 1000);
        assert_eq!(
            parsed.events[0].payload,
            EventPayload::PtyOutput {
                pane_id: 0,
                data: b"hello".to_vec()
            }
        );
        assert_eq!(parsed.events[1].timestamp_us, 2000);
        assert_eq!(parsed.events[2].timestamp_us, 3000);

        // First event should create a seek entry.
        assert_ne!(parsed.seek_index, []);
        assert_eq!(parsed.seek_index[0].timestamp_us, 1000);
    }

    #[test]
    fn writer_seek_index_intervals() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("test.frec");
        let metadata = test_metadata();

        let (handle, mut join) =
            start_recording_with_idle_close(&path, metadata, 256, NEVER_IDLE).unwrap();

        // Write events spanning 3.5 seconds — should produce ~4 seek entries.
        for i in 0..35 {
            handle.send(RecordingEvent {
                timestamp_us: i * 100_000, // 0, 100ms, 200ms, ..., 3400ms
                payload: EventPayload::PtyOutput {
                    pane_id: 0,
                    data: vec![b'A' + (i % 26) as u8],
                },
            });
        }

        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);

        assert_eq!(parsed.events.len(), 35);
        // First entry at t=0, then at t>=1s, t>=2s, t>=3s → 4 entries.
        assert_eq!(parsed.seek_index.len(), 4);
        assert_eq!(parsed.seek_index[0].timestamp_us, 0);
        assert!(parsed.seek_index[1].timestamp_us >= 1_000_000);
        assert!(parsed.seek_index[2].timestamp_us >= 2_000_000);
        assert!(parsed.seek_index[3].timestamp_us >= 3_000_000);
    }

    #[test]
    fn writer_event_ordering_preserved() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("test.frec");
        let metadata = test_metadata();

        let (handle, mut join) = start_recording(&path, metadata, 256).unwrap();

        for i in 0..100u64 {
            handle.send(RecordingEvent {
                timestamp_us: i * 10,
                payload: EventPayload::PtyInput {
                    pane_id: 0,
                    data: vec![i as u8],
                },
            });
        }

        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);

        assert_eq!(parsed.events.len(), 100);
        assert_eq!(parsed.total_events, 100);
        for (i, event) in parsed.events.iter().enumerate() {
            assert_eq!(event.timestamp_us, (i as u64) * 10);
        }
    }

    /// Integration test: exercises the `RecordingHandle::emit()` convenience
    /// method with a realistic mix of event types, then verifies the full
    /// round-trip through the writer thread and parser.
    #[test]
    fn integration_mixed_event_types() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("mixed.frec");
        let metadata = test_metadata();

        let (handle, mut join) = start_recording(&path, metadata, 256).unwrap();

        // Simulate a realistic session: window create, PTY output, keyboard input,
        // mouse events, clipboard paste, selection, pane close, window close.
        handle.emit(EventPayload::WindowCreate {
            window_id: 0,
            width_px: 1920,
            height_px: 1080,
            x: 0,
            y: 0,
        });
        handle.emit(EventPayload::PtyOutput {
            pane_id: 0,
            data: b"$ ls\r\n".to_vec(),
        });
        handle.emit(EventPayload::KeyboardInput {
            window_id: 0,
            pane_id: 0,
            key_name: "l".to_string(),
            modifiers: 0,
            encoded: b"l".to_vec(),
        });
        handle.emit(EventPayload::MouseMove {
            window_id: 0,
            pane_id: 0,
            x: 10,
            y: 5,
            coalesced_count: 1,
        });
        handle.emit(EventPayload::MouseButton {
            window_id: 0,
            pane_id: 0,
            button: 0,
            pressed: true,
            x: 10,
            y: 5,
        });
        handle.emit(EventPayload::MouseScroll {
            window_id: 0,
            pane_id: 0,
            delta_x: 0.0,
            delta_y: -3.0,
        });
        handle.emit(EventPayload::ClipboardPaste {
            pane_id: 0,
            data: b"pasted text".to_vec(),
        });
        handle.emit(EventPayload::SelectionEvent {
            pane_id: 0,
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 10,
            is_block: false,
        });
        handle.emit(EventPayload::PaneClose { pane_id: 0 });
        handle.emit(EventPayload::WindowClose { window_id: 0 });

        // Drop handle to trigger finalization.
        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);

        assert_eq!(parsed.events.len(), 10);
        assert_eq!(parsed.total_events, 10);

        // Verify event types in order.
        let expected_types = [
            EventType::WindowCreate,
            EventType::PtyOutput,
            EventType::KeyboardInput,
            EventType::MouseMove,
            EventType::MouseButton,
            EventType::MouseScroll,
            EventType::ClipboardPaste,
            EventType::SelectionEvent,
            EventType::PaneClose,
            EventType::WindowClose,
        ];
        for (i, expected) in expected_types.iter().enumerate() {
            assert_eq!(
                parsed.events[i].payload.event_type(),
                *expected,
                "Event {i} type mismatch"
            );
        }

        // Verify timestamps are monotonically non-decreasing.
        for window in parsed.events.windows(2) {
            assert!(
                window[1].timestamp_us >= window[0].timestamp_us,
                "Timestamps not monotonic"
            );
        }

        // Verify footer duration covers the event span.
        assert!(parsed.total_duration_us >= parsed.events.last().unwrap().timestamp_us);
    }

    // ── Block writer ────────────────────────────────────────────────────────

    /// One block found in a v3 file's event region.
    struct BlockInfo {
        /// File offset of the block header.
        offset: u64,
        raw_len: usize,
        events: Vec<RecordingEvent>,
    }

    /// Decode the block whose header starts at `offset` in `data`.
    fn decode_block_at(data: &[u8], offset: usize) -> (BlockInfo, usize) {
        use std::io::Read;

        let stored_len = read_u32_le(data, offset).unwrap() as usize;
        let raw_len = read_u32_le(data, offset + 4).unwrap() as usize;
        let start = offset + BLOCK_HEADER_SIZE;
        let stored = &data[start..start + stored_len];
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(stored)
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw.len(), raw_len);
        let mut events = Vec::new();
        parse_event_records(&raw, 0, raw.len(), TypeByteCheck::Ignored, &mut events).unwrap();
        (
            BlockInfo {
                offset: offset as u64,
                raw_len,
                events,
            },
            start + stored_len,
        )
    }

    /// Walk every block between the header and the seek index of a finished v3 file.
    fn blocks_of(data: &[u8]) -> Vec<BlockInfo> {
        let meta_len = read_u32_le(data, 9).unwrap() as usize;
        let mut pos = HEADER_FIXED_SIZE + meta_len;
        let footer_start = data.len() - FOOTER_SIZE_V3;
        let seek_index_offset = read_u64_le(data, footer_start).unwrap() as usize;
        let mut blocks = Vec::new();
        while pos < seek_index_offset {
            let (block, next) = decode_block_at(data, pos);
            blocks.push(block);
            pos = next;
        }
        assert_eq!(pos, seek_index_offset, "blocks must end at the seek index");
        blocks
    }

    fn new_block_writer() -> BlockWriter<Vec<u8>> {
        let mut writer = BlockWriter::new(Vec::new(), Arc::new(AtomicU64::new(0)));
        writer.write_header(&test_metadata()).unwrap();
        writer
    }

    fn output_event(timestamp_us: u64, len: usize) -> RecordingEvent {
        RecordingEvent {
            timestamp_us,
            payload: EventPayload::PtyOutput {
                pane_id: 0,
                data: vec![7; len],
            },
        }
    }

    /// The record of `event` built in two steps (payload first, then header and
    /// payload copied together): what the writer did before it serialized straight
    /// into the block buffer. The streaming encoding must match it byte for byte.
    fn reference_record(event: &RecordingEvent) -> Vec<u8> {
        let payload_bytes = rmp_serde::to_vec_named(&event.payload).unwrap();
        let payload_len = u32::try_from(payload_bytes.len()).unwrap();
        let mut record = Vec::with_capacity(EVENT_HEADER_SIZE + payload_bytes.len());
        record.extend_from_slice(&event.timestamp_us.to_le_bytes());
        record.push(event.payload.event_type().to_u8());
        record.extend_from_slice(&payload_len.to_le_bytes());
        record.extend_from_slice(&payload_bytes);
        record
    }

    fn record_len(event: &RecordingEvent) -> usize {
        reference_record(event).len()
    }

    fn timestamps(block: &BlockInfo) -> Vec<u64> {
        block.events.iter().map(|e| e.timestamp_us).collect()
    }

    #[test]
    fn writer_round_trips_every_event_type_as_v3() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("all.frec");
        let samples = every_event_type_sample();

        let (handle, mut join) = start_recording(&path, test_metadata(), 64).unwrap();
        for event in &samples {
            handle.send(event.clone());
        }
        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);
        assert_eq!(parsed.version, FrecVersion::V3);
        assert_eq!(parsed.events, samples);
        assert_eq!(parsed.dropped_events, 0);
        assert_eq!(parsed.total_events, samples.len() as u64);
        assert_eq!(parsed.total_duration_us, 2600);
    }

    #[test]
    fn block_closes_when_the_time_span_is_reached() {
        let mut writer = new_block_writer();
        for ts in [0, 500_000, 990_000, 1_000_000] {
            writer.push_event(&output_event(ts, 4)).unwrap();
        }
        writer.finalize().unwrap();

        let blocks = blocks_of(&writer.out);
        assert_eq!(blocks.len(), 2);
        assert_eq!(timestamps(&blocks[0]), [0, 500_000, 990_000]);
        assert_eq!(timestamps(&blocks[1]), [1_000_000]);
    }

    #[test]
    fn block_closes_at_the_raw_size_target() {
        let mut writer = new_block_writer();
        let sample = output_event(0, 100_000);
        let len = record_len(&sample);
        for _ in 0..25 {
            writer.push_event(&sample).unwrap();
        }
        writer.finalize().unwrap();

        let blocks = blocks_of(&writer.out);
        assert!(blocks.len() > 1);
        assert_eq!(blocks.iter().map(|b| b.events.len()).sum::<usize>(), 25);
        for (i, block) in blocks.iter().enumerate() {
            assert!(block.raw_len <= BLOCK_TARGET_RAW_LEN);
            if i + 1 < blocks.len() {
                // Closed because one more record would not have fit.
                assert!(block.raw_len + len > BLOCK_TARGET_RAW_LEN);
            }
        }
    }

    #[test]
    fn block_closes_as_soon_as_it_reaches_the_target_exactly() {
        let mut writer = new_block_writer();
        let overhead = record_len(&output_event(0, 100_000)) - 100_000;
        let exact = output_event(0, BLOCK_TARGET_RAW_LEN - overhead);
        assert_eq!(record_len(&exact), BLOCK_TARGET_RAW_LEN);

        writer.push_event(&exact).unwrap();
        assert!(writer.first_ts.is_none(), "block must already be written");
        writer.push_event(&output_event(0, 4)).unwrap();
        writer.finalize().unwrap();

        let blocks = blocks_of(&writer.out);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].events.len(), 1);
        assert_eq!(blocks[1].events.len(), 1);
    }

    #[test]
    fn oversized_event_sits_alone_in_its_own_block() {
        let mut writer = new_block_writer();
        writer.push_event(&output_event(1, 4)).unwrap();
        writer.push_event(&output_event(2, 4)).unwrap();
        writer
            .push_event(&output_event(3, 2 * 1024 * 1024))
            .unwrap();
        writer.push_event(&output_event(4, 4)).unwrap();
        writer.finalize().unwrap();

        let blocks = blocks_of(&writer.out);
        assert_eq!(blocks.len(), 3);
        assert_eq!(timestamps(&blocks[0]), [1, 2]);
        assert_eq!(timestamps(&blocks[1]), [3]);
        assert!(blocks[1].raw_len > BLOCK_TARGET_RAW_LEN);
        assert_eq!(timestamps(&blocks[2]), [4]);
    }

    #[test]
    fn seek_entries_match_blocks_and_point_at_block_headers() {
        let mut writer = new_block_writer();
        for i in 0..35u64 {
            writer.push_event(&output_event(i * 100_000, 4)).unwrap();
        }
        writer.finalize().unwrap();

        let parsed = parse_recording_from_bytes(&writer.out).unwrap();
        let blocks = blocks_of(&writer.out);
        assert_eq!(blocks.len(), 4);
        assert_eq!(parsed.seek_index.len(), blocks.len());
        for (entry, block) in parsed.seek_index.iter().zip(&blocks) {
            assert_eq!(entry.file_offset, block.offset);
            assert_eq!(entry.timestamp_us, block.events[0].timestamp_us);
            // The bytes at the offset decode as a block.
            let offset = usize::try_from(entry.file_offset).unwrap();
            let (decoded, _) = decode_block_at(&writer.out, offset);
            assert_eq!(decoded.events, block.events);
        }
        assert_eq!(parsed.events.len(), 35);
    }

    #[test]
    fn idle_tick_writes_the_open_block_and_is_a_no_op_otherwise() {
        let mut writer = new_block_writer();
        let header_len = writer.out.len();

        writer.idle_tick().unwrap();
        assert_eq!(
            writer.out.len(),
            header_len,
            "no open block: nothing written"
        );

        writer.push_event(&output_event(5, 4)).unwrap();
        assert_eq!(
            writer.out.len(),
            header_len,
            "block stays open until closed"
        );
        writer.idle_tick().unwrap();
        assert!(writer.out.len() > header_len);
        assert_eq!(u64::try_from(writer.out.len()).unwrap(), writer.offset);
        let (block, end) = decode_block_at(&writer.out, header_len);
        assert_eq!(timestamps(&block), [5]);
        assert_eq!(end, writer.out.len());

        let after_tick = writer.out.len();
        writer.idle_tick().unwrap();
        assert_eq!(writer.out.len(), after_tick);

        writer.finalize().unwrap();
        let parsed = parse_recording_from_bytes(&writer.out).unwrap();
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.seek_index.len(), 1);
    }

    #[test]
    fn block_limit_boundary() {
        // Building a record of this size in a unit test would allocate and serialize
        // tens of megabytes, so the limit check is tested directly.
        assert!(!exceeds_block_limit(MAX_BLOCK_RAW_LEN));
        assert!(exceeds_block_limit(MAX_BLOCK_RAW_LEN + 1));
        assert!(!exceeds_block_limit(0));
    }

    #[test]
    fn dropped_events_are_counted_in_the_footer() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("dropped.frec");

        // A channel of two that nothing is draining yet.
        let (tx, rx) = crossbeam_channel::bounded(2);
        let dropped = Arc::new(AtomicU64::new(0));
        let handle = RecordingHandle {
            tx,
            start: std::time::Instant::now(),
            dropped: Arc::clone(&dropped),
            health: Arc::new(WriterHealth::new()),
        };
        for i in 0..5 {
            handle.send(output_event(i, 4));
        }
        assert_eq!(dropped.load(Ordering::Relaxed), 3);

        let (writer_thread, health) =
            spawn_writer(&path, test_metadata(), rx, dropped, IDLE_CLOSE).unwrap();
        let mut join = RecordingJoinHandle {
            inner: Some(writer_thread),
            health,
        };
        drop(handle);
        join.join();

        let parsed = read_frec_file(&path);
        assert_eq!(parsed.events.len(), 2);
        assert_eq!(parsed.total_events, 2);
        assert_eq!(parsed.dropped_events, 3);
    }

    /// A handle over a queue of one that nothing drains, so what is queued and
    /// what is dropped does not depend on any writer.
    fn undrained_handle() -> (RecordingHandle, crossbeam_channel::Receiver<RecordingEvent>) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let handle = RecordingHandle {
            tx,
            start: std::time::Instant::now(),
            dropped: Arc::new(AtomicU64::new(0)),
            health: Arc::new(WriterHealth::new()),
        };
        (handle, rx)
    }

    /// Long enough that a test which waits for it has hung.
    fn far_off() -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_secs(3600)
    }

    #[test]
    fn emit_by_queues_at_once_when_there_is_room_even_past_the_deadline() {
        let (handle, rx) = undrained_handle();
        let past = std::time::Instant::now();

        let queued = handle.emit_by(output_event(1, 4).payload, past);

        assert_eq!(queued, EventQueued::Queued);
        assert_eq!(rx.len(), 1);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn emit_by_waits_for_a_full_queue_to_be_drained() {
        let (handle, rx) = undrained_handle();
        handle.send(output_event(1, 4));
        let (returned_tx, returned_rx) = crossbeam_channel::bounded(1);
        let sender = handle.clone();
        let waiting = std::thread::spawn(move || {
            let queued = sender.emit_by(output_event(2, 4).payload, far_off());
            returned_tx.send(queued).unwrap();
        });

        // It cannot have returned: the queue is full until the receive below.
        assert!(returned_rx.try_recv().is_err());
        rx.recv().unwrap();

        assert_eq!(returned_rx.recv(), Ok(EventQueued::Queued));
        assert_eq!(rx.len(), 1);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 0);
        waiting.join().unwrap();
    }

    #[test]
    fn emit_by_drops_and_counts_once_when_the_queue_stays_full() {
        let (handle, _rx) = undrained_handle();
        handle.send(output_event(1, 4));
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(20);

        let queued = handle.emit_by(output_event(2, 4).payload, deadline);

        assert_eq!(queued, EventQueued::Dropped);
        assert!(std::time::Instant::now() >= deadline);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn emit_by_does_not_wait_for_a_writer_that_is_gone() {
        let (handle, rx) = undrained_handle();
        handle.send(output_event(1, 4));
        drop(rx);
        let deadline = far_off();

        let queued = handle.emit_by(output_event(2, 4).payload, deadline);

        assert_eq!(queued, EventQueued::Dropped);
        assert!(std::time::Instant::now() < deadline);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn try_send_reports_an_event_the_full_queue_drops() {
        let (handle, _rx) = undrained_handle();
        assert_eq!(handle.try_send(output_event(1, 4)), EventQueued::Queued);
        assert_eq!(handle.try_send(output_event(2, 4)), EventQueued::Dropped);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn try_send_reports_an_event_dropped_when_the_writer_is_gone() {
        let (handle, rx) = undrained_handle();
        drop(rx);
        assert_eq!(handle.try_send(output_event(1, 4)), EventQueued::Dropped);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn try_emit_reports_whether_its_event_was_queued() {
        let (handle, rx) = undrained_handle();
        let reset = || EventPayload::TerminalReset { pane_id: 0 };
        assert_eq!(handle.try_emit(reset()), EventQueued::Queued);
        assert_eq!(handle.try_emit(reset()), EventQueued::Dropped);
        assert_eq!(rx.try_recv().unwrap().payload, reset());
        assert_eq!(handle.try_emit(reset()), EventQueued::Queued);
        drop(rx);
        assert_eq!(handle.try_emit(reset()), EventQueued::Dropped);
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn send_and_emit_count_the_events_they_drop() {
        let (handle, _rx) = undrained_handle();
        handle.send(output_event(1, 4));
        handle.send(output_event(2, 4));
        handle.emit(EventPayload::TerminalReset { pane_id: 0 });
        assert_eq!(handle.dropped.load(Ordering::Relaxed), 2);
    }

    // ── Flush and finish at exit ────────────────────────────────────────────
    //
    // The writer registry is process-global, so every assertion below is about the
    // file of the recording the test started, never about the registry as a whole.

    /// Walk the blocks of a v3 file that has no footer yet (a recording still open).
    /// Every block must be complete: the walk has to end exactly at the file's end.
    fn blocks_of_open_file(data: &[u8]) -> Vec<BlockInfo> {
        let meta_len = read_u32_le(data, 9).unwrap() as usize;
        let mut pos = HEADER_FIXED_SIZE + meta_len;
        let mut blocks = Vec::new();
        while pos < data.len() {
            let (block, next) = decode_block_at(data, pos);
            blocks.push(block);
            pos = next;
        }
        assert_eq!(
            pos,
            data.len(),
            "the open file must end on a block boundary"
        );
        blocks
    }

    fn short_event(timestamp_us: u64) -> RecordingEvent {
        RecordingEvent {
            timestamp_us,
            payload: EventPayload::WindowClose { window_id: 0 },
        }
    }

    #[test]
    fn flush_writes_the_open_block_without_a_footer() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("flush.frec");
        let (handle, mut join) =
            start_recording_with_idle_close(&path, test_metadata(), 64, NEVER_IDLE).unwrap();

        handle.send(short_event(1000));
        handle.send(short_event(2000));
        flush_active_recordings(std::time::Duration::from_secs(5));

        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[..4], FREC_MAGIC);
        assert_eq!(data[4], FREC_VERSION);
        assert_eq!(
            read_u32_le(&data, 5).unwrap(),
            FLAG_DEFLATE_BLOCKS,
            "header flags"
        );
        let blocks = blocks_of_open_file(&data);
        assert_eq!(blocks.len(), 1);
        assert_eq!(timestamps(&blocks[0]), [1000, 2000]);

        drop(handle);
        join.join();
        let parsed = read_frec_file(&path);
        assert_eq!(parsed.total_events, 2);
        assert_eq!(timestamps_of(&parsed), [1000, 2000]);
    }

    fn timestamps_of(parsed: &ParsedRecording) -> Vec<u64> {
        parsed.events.iter().map(|e| e.timestamp_us).collect()
    }

    #[test]
    fn flush_with_nothing_open_writes_nothing() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("flush-empty.frec");
        let (handle, mut join) =
            start_recording_with_idle_close(&path, test_metadata(), 64, NEVER_IDLE).unwrap();
        let limit = std::time::Duration::from_secs(5);

        // The writer answers only after it has written the header.
        flush_active_recordings(limit);
        let header_only = std::fs::read(&path).unwrap();
        assert_eq!(blocks_of_open_file(&header_only).len(), 0);

        handle.send(short_event(10));
        flush_active_recordings(limit);
        let one_block = std::fs::read(&path).unwrap();
        assert_eq!(blocks_of_open_file(&one_block).len(), 1);

        flush_active_recordings(limit);
        assert_eq!(std::fs::read(&path).unwrap(), one_block);

        drop(handle);
        join.join();
        assert_eq!(read_frec_file(&path).total_events, 1);
    }

    #[test]
    fn finish_clears_the_swap_and_waits_for_the_footer() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("finish.frec");
        let swap = empty_recording_swap();
        let (handle, _join) = start_recording(&path, test_metadata(), 64).unwrap();
        handle.send(short_event(5));
        swap.store(Some(Arc::new(handle)));

        assert_eq!(
            finish_recordings(&swap, std::time::Duration::from_secs(10)),
            FinishOutcome::AllFinished
        );
        assert!(swap.load().is_none());

        // `parse_recording` requires the footer and seek index.
        let parsed = read_frec_file(&path);
        assert_eq!(parsed.total_events, 1);
        assert_eq!(parsed.seek_index.len(), 1);
    }

    #[test]
    fn finish_times_out_while_a_handle_is_still_alive() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("finish-held.frec");
        let swap = empty_recording_swap();
        let (handle, _join) = start_recording(&path, test_metadata(), 64).unwrap();
        let keeper = handle.clone();
        swap.store(Some(Arc::new(handle)));

        assert_eq!(
            finish_recordings(&swap, std::time::Duration::from_millis(100)),
            FinishOutcome::TimedOut
        );

        drop(keeper);
        assert_eq!(
            finish_recordings(&swap, std::time::Duration::from_secs(10)),
            FinishOutcome::AllFinished
        );
        assert_eq!(read_frec_file(&path).total_events, 0);
    }

    /// Name of the thread the panic hook test panics on; the counting hook ignores
    /// every other thread.
    const HOOK_TEST_THREAD: &str = "frec-panic-hook-test";

    // The panic hook is process-global, so this test holds the serial guard and its
    // counting hook counts only the panic of its own thread; a panic from anywhere
    // else is passed to the hook that was installed before, which keeps its output.
    // The original hook is restored whatever the outcome of the assertions.
    #[test]
    fn panic_hook_runs_the_previous_hook_and_flushes() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("panic.frec");
        let (handle, mut join) =
            start_recording_with_idle_close(&path, test_metadata(), 64, NEVER_IDLE).unwrap();
        handle.send(short_event(77));

        let calls = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&calls);
        let original: Arc<PanicHook> = Arc::new(std::panic::take_hook());
        let forward = Arc::clone(&original);
        let previous: PanicHook = Box::new(move |info| {
            if std::thread::current().name() == Some(HOOK_TEST_THREAD) {
                seen.fetch_add(1, Ordering::SeqCst);
            } else {
                forward(info);
            }
        });
        std::panic::set_hook(chain_flush_on_panic(
            previous,
            std::time::Duration::from_secs(5),
        ));

        let panicked = std::thread::Builder::new()
            .name(HOOK_TEST_THREAD.to_string())
            .spawn(|| {
                let boom = std::hint::black_box(0);
                assert_eq!(boom, 1, "deliberate panic for the hook test");
            })
            .unwrap()
            .join();

        drop(std::panic::take_hook());
        std::panic::set_hook(Box::new(move |info| original(info)));

        assert!(panicked.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let blocks = blocks_of_open_file(&std::fs::read(&path).unwrap());
        assert_eq!(blocks.len(), 1);
        assert_eq!(timestamps(&blocks[0]), [77]);

        drop(handle);
        join.join();
    }

    #[test]
    fn flush_from_a_writer_thread_sends_nothing() {
        let _serial = serial();
        // A registered stand-in that records what it is asked, so the outcome does
        // not depend on any real writer's timing.
        let id = NEXT_WRITER_ID.fetch_add(1, Ordering::Relaxed);
        let (control_tx, control_rx) = crossbeam_channel::unbounded();
        let (_done_tx, done_rx) = crossbeam_channel::bounded(1);
        ACTIVE_WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ActiveWriter {
                id,
                control: control_tx,
                done: done_rx,
            });
        let short = std::time::Duration::from_millis(20);

        std::thread::Builder::new()
            .name(WRITER_THREAD_NAME.to_string())
            .spawn(move || flush_active_recordings(short))
            .unwrap()
            .join()
            .unwrap();
        assert!(control_rx.try_recv().is_err(), "writer thread must skip");

        // From any other thread the same call does send a request (and times out
        // waiting for the stand-in's acknowledgement).
        flush_active_recordings(short);
        assert!(matches!(control_rx.try_recv(), Ok(WriterControl::Flush(_))));

        deregister_writer(id);
    }

    // ── File permissions ────────────────────────────────────────────────────

    #[cfg(unix)]
    #[test]
    fn recording_file_is_owner_only_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let _serial = serial();

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("private.frec");
        let (handle, mut join) = start_recording(&path, test_metadata(), 64).unwrap();
        drop(handle);
        join.join();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "new recording must be owner-only, got {mode:o}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn existing_wide_recording_file_is_tightened_to_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let _serial = serial();

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("old.frec");
        std::fs::write(&path, b"stale contents from an earlier run").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let (handle, mut join) = start_recording(&path, test_metadata(), 64).unwrap();
        drop(handle);
        join.join();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "pre-existing 0644 file must become 0600");
        // Truncation semantics are preserved: the stale bytes are gone and the
        // result parses as a valid recording.
        assert_eq!(read_frec_file(&path).metadata, test_metadata());
    }

    // ── Echo-off redaction ──────────────────────────────────────────────────

    fn sample_keyboard_input() -> EventPayload {
        EventPayload::KeyboardInput {
            window_id: 1,
            pane_id: 2,
            key_name: "p".to_string(),
            modifiers: 0b0101,
            encoded: b"p".to_vec(),
        }
    }

    #[test]
    fn redaction_is_identity_while_echoing() {
        let samples = [
            sample_keyboard_input(),
            EventPayload::ClipboardPaste {
                pane_id: 2,
                data: b"hunter2".to_vec(),
            },
            EventPayload::PtyInput {
                pane_id: 2,
                data: b"hunter2\r".to_vec(),
            },
        ];
        for payload in samples {
            assert_eq!(
                redact_input_for_echo(payload.clone(), PtyEchoState::Echoing),
                payload
            );
        }
    }

    #[test]
    fn redaction_blanks_keyboard_input_but_keeps_timing_metadata() {
        assert_eq!(
            redact_input_for_echo(sample_keyboard_input(), PtyEchoState::EchoOff),
            EventPayload::KeyboardInput {
                window_id: 1,
                pane_id: 2,
                key_name: "<redacted>".to_string(),
                modifiers: 0b0101,
                encoded: Vec::new(),
            }
        );
    }

    #[test]
    fn redaction_blanks_paste_and_pty_input_data() {
        assert_eq!(
            redact_input_for_echo(
                EventPayload::ClipboardPaste {
                    pane_id: 2,
                    data: b"hunter2".to_vec(),
                },
                PtyEchoState::EchoOff
            ),
            EventPayload::ClipboardPaste {
                pane_id: 2,
                data: Vec::new(),
            }
        );
        assert_eq!(
            redact_input_for_echo(
                EventPayload::PtyInput {
                    pane_id: 2,
                    data: b"hunter2\r".to_vec(),
                },
                PtyEchoState::EchoOff
            ),
            EventPayload::PtyInput {
                pane_id: 2,
                data: Vec::new(),
            }
        );
    }

    #[test]
    fn redaction_passes_other_payloads_through_while_echo_off() {
        let samples = [
            EventPayload::PtyOutput {
                pane_id: 2,
                data: b"Password: ".to_vec(),
            },
            EventPayload::PaneResize {
                pane_id: 2,
                cols: 80,
                rows: 24,
            },
            EventPayload::BellEvent {
                pane_id: 2,
                bell_type: 0,
            },
        ];
        for payload in samples {
            assert_eq!(
                redact_input_for_echo(payload.clone(), PtyEchoState::EchoOff),
                payload
            );
        }
    }

    #[test]
    fn echo_state_reads_the_shared_flag() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert_eq!(
            PtyEchoState::from_echo_off_flag(&flag),
            PtyEchoState::Echoing
        );
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            PtyEchoState::from_echo_off_flag(&flag),
            PtyEchoState::EchoOff
        );
    }

    #[test]
    fn recording_context_emit_input_redacts_only_while_echo_is_off() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("redact.frec");
        let (handle, mut join) = start_recording(&path, test_metadata(), 64).unwrap();
        let echo_off = std::sync::atomic::AtomicBool::new(false);
        let ctx = RecordingContext {
            handle: &handle,
            window_id: 1,
            pane_id: 2,
            echo_off: &echo_off,
        };

        ctx.emit_input(sample_keyboard_input());
        echo_off.store(true, std::sync::atomic::Ordering::Relaxed);
        ctx.emit_input(sample_keyboard_input());
        ctx.emit_input(EventPayload::ClipboardPaste {
            pane_id: 2,
            data: b"secret".to_vec(),
        });
        drop(handle);
        join.join();

        let events = read_frec_file(&path).events;
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].payload, sample_keyboard_input());
        assert_eq!(
            events[1].payload,
            redact_input_for_echo(sample_keyboard_input(), PtyEchoState::EchoOff)
        );
        assert_eq!(
            events[2].payload,
            EventPayload::ClipboardPaste {
                pane_id: 2,
                data: Vec::new(),
            }
        );
    }

    // ── Encoding and block cap ──────────────────────────────────────────────

    #[test]
    fn streamed_records_are_byte_identical_to_the_two_step_encoding() {
        let mut events = every_event_type_sample();
        // Bytes of 0x80 and above take two bytes each in a `MessagePack` array.
        events.push(RecordingEvent {
            timestamp_us: 9_000,
            payload: EventPayload::PtyOutput {
                pane_id: 3,
                data: (0..=255).collect(),
            },
        });
        let mut writer = BlockWriter::new(Vec::new(), Arc::new(AtomicU64::new(0)));
        let mut expected = Vec::new();
        for event in &events {
            let before = writer.raw.len();
            let len = writer.append_record(event).unwrap();
            let reference = reference_record(event);
            assert_eq!(len, reference.len(), "{:?}", event.payload.event_type());
            assert_eq!(&writer.raw[before..], reference.as_slice());
            expected.extend_from_slice(&reference);
        }
        assert_eq!(writer.raw, expected);
    }

    #[test]
    fn the_block_cap_covers_a_clipboard_cap_paste_of_high_bytes() {
        // A byte of 0x80 or above is two bytes in the encoded array, so the record of
        // a paste is about twice the paste.
        let data = vec![0xff_u8; 1024 * 1024];
        let event = RecordingEvent {
            timestamp_us: 0,
            payload: EventPayload::ClipboardPaste { pane_id: 0, data },
        };
        let len = record_len(&event);
        assert!(len >= 2 * 1024 * 1024, "{len}");
        assert!(len <= 2 * 1024 * 1024 + 64, "{len}");

        let paste_cap = std::hint::black_box(64 * 1024 * 1024_usize);
        let worst_record = 2 * paste_cap + 64;
        assert!(!exceeds_block_limit(worst_record));
        assert_eq!(MAX_BLOCK_RAW_LEN, 144 * 1024 * 1024);
    }

    #[test]
    fn block_buffer_is_reused_and_shrunk_only_after_a_very_large_block() {
        let mut writer = new_block_writer();
        assert!(writer.raw.capacity() >= BLOCK_TARGET_RAW_LEN + BLOCK_BUFFER_SLACK);

        // Ordinary blocks keep their allocation.
        let before = writer.raw.capacity();
        for i in 0..4 {
            writer.push_event(&output_event(i, 1000)).unwrap();
            writer.idle_tick().unwrap();
        }
        assert_eq!(writer.raw.capacity(), before);

        // One event several times the target grows the buffer; closing its block
        // gives the memory back.
        writer
            .push_event(&output_event(10, 5 * BLOCK_TARGET_RAW_LEN))
            .unwrap();
        assert!(writer.raw.capacity() <= BLOCK_BUFFER_SHRINK_ABOVE);
        assert!(
            writer.first_ts.is_none(),
            "the large block is already closed"
        );
    }

    #[test]
    fn discarding_a_large_record_gives_the_memory_back_with_no_block_open() {
        let mut writer = new_block_writer();
        // A record several times the shrink threshold, appended as an over-limit
        // record would be (building one past the real limit would need over 144 MiB).
        writer
            .append_record(&output_event(0, 5 * BLOCK_TARGET_RAW_LEN))
            .unwrap();
        assert!(writer.raw.capacity() > BLOCK_BUFFER_SHRINK_ABOVE);
        assert!(writer.first_ts.is_none(), "no block is open");

        writer.discard_record(0);
        assert_eq!(writer.raw.len(), 0);
        assert!(writer.raw.capacity() <= BLOCK_BUFFER_SHRINK_ABOVE);
    }

    // ── Write failures ──────────────────────────────────────────────────────

    /// A sink that takes `limit` bytes in total (a write that crosses the limit is
    /// accepted partway), then fails every write: a disk that fills up.
    struct LimitedSink {
        written: Vec<u8>,
        limit: usize,
    }

    impl Write for LimitedSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let room = self.limit.saturating_sub(self.written.len());
            if room == 0 {
                return Err(std::io::Error::other("disk full"));
            }
            let n = room.min(buf.len());
            self.written.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Bytes of the header, and of the header plus one block of the events at
    /// timestamps 0, 1 and 2, as a healthy writer writes them.
    fn header_and_first_block_len() -> (usize, usize) {
        let mut writer = new_block_writer();
        let header = writer.out.len();
        for ts in 0..3 {
            writer.push_event(&output_event(ts, 4)).unwrap();
        }
        writer.idle_tick().unwrap();
        (header, writer.out.len())
    }

    fn failing_writer(limit: usize) -> (BlockWriter<LimitedSink>, Arc<AtomicU64>) {
        let dropped = Arc::new(AtomicU64::new(0));
        let sink = LimitedSink {
            written: Vec::new(),
            limit,
        };
        let mut writer = BlockWriter::new(sink, Arc::clone(&dropped));
        writer.write_header(&test_metadata()).unwrap();
        (writer, dropped)
    }

    #[test]
    fn a_failed_first_block_counts_its_events_and_everything_after_as_dropped() {
        let (header, _) = header_and_first_block_len();
        let (mut writer, dropped) = failing_writer(header + 3);

        for ts in 0..3 {
            writer.push_event(&output_event(ts, 4)).unwrap();
        }
        // The next event is past the time span, so it closes the block, and the write
        // fails partway through.
        let failure = writer.push_event(&output_event(2_000_000, 4));
        assert!(matches!(failure, Err(RecordingError::Io(_))));
        assert_eq!(writer.state, SinkState::Failed);
        // Three events of the lost block plus the one that triggered the close.
        assert_eq!(dropped.load(Ordering::Relaxed), 4);
        assert_eq!(writer.events_written, 0);

        for ts in 3_000_000..3_000_005 {
            writer.push_event(&output_event(ts, 4)).unwrap();
        }
        assert_eq!(dropped.load(Ordering::Relaxed), 9);
        assert_eq!(writer.events_written, 0);

        let size = writer.out.written.len();
        assert_eq!(size, header + 3, "nothing is written after the failure");
        writer.idle_tick().unwrap();
        writer.finalize().unwrap();
        assert_eq!(writer.out.written.len(), size, "no footer onto a torn file");
        assert_ne!(
            &writer.out.written[size.saturating_sub(4)..],
            FREC_MAGIC,
            "the file must not look finished"
        );
    }

    #[test]
    fn a_failure_after_a_good_block_keeps_that_block_counted() {
        let (header, first_block_end) = header_and_first_block_len();
        let (mut writer, dropped) = failing_writer(first_block_end + 2);

        for ts in 0..3 {
            writer.push_event(&output_event(ts, 4)).unwrap();
        }
        // Closes the first block (written), and opens a second.
        writer.push_event(&output_event(1_000_000, 4)).unwrap();
        writer.push_event(&output_event(1_000_001, 4)).unwrap();
        assert_eq!(writer.events_written, 3);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        assert_eq!(writer.state, SinkState::Writable);

        // Closing the second block fails: its two events are lost.
        assert!(writer.idle_tick().is_err());
        assert_eq!(writer.state, SinkState::Failed);
        assert_eq!(writer.events_written, 3);
        assert_eq!(dropped.load(Ordering::Relaxed), 2);

        writer.push_event(&output_event(5_000_000, 4)).unwrap();
        assert_eq!(dropped.load(Ordering::Relaxed), 3);

        // The first block is intact and still the only complete one in the file.
        assert!(header < first_block_end);
        writer.finalize().unwrap();
        assert_eq!(writer.out.written.len(), first_block_end + 2);
        let (block, end) = decode_block_at(&writer.out.written, header);
        assert_eq!(timestamps(&block), [0, 1, 2]);
        assert_eq!(end, first_block_end);
    }

    #[test]
    fn a_header_write_failure_stops_the_writer() {
        let dropped = Arc::new(AtomicU64::new(0));
        let sink = LimitedSink {
            written: Vec::new(),
            limit: 3,
        };
        let mut writer = BlockWriter::new(sink, Arc::clone(&dropped));
        assert!(writer.write_header(&test_metadata()).is_err());
        writer.push_event(&output_event(0, 4)).unwrap();
        writer.finalize().unwrap();
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        assert_eq!(writer.out.written.len(), 3);
    }

    // ── Writer thread panics ────────────────────────────────────────────────

    /// A sink whose first write panics, standing in for a writer thread that dies.
    struct PanickingSink;

    impl Write for PanickingSink {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            // `resume_unwind` unwinds without running the panic hook.
            std::panic::resume_unwind(Box::new("sink panics"));
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn is_registered(id: u64) -> bool {
        ACTIVE_WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|w| w.id == id)
    }

    #[test]
    fn a_writer_thread_that_panics_leaves_no_registry_entry() {
        let _serial = serial();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let writer = BlockWriter::new(PanickingSink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();

        assert!(
            handle.join().is_err(),
            "the writer thread must have panicked"
        );
        assert!(!is_registered(id));
        drop(tx);
        // Nothing is left to wait for, but the panic is remembered.
        assert_eq!(
            finish_recordings(&empty_recording_swap(), std::time::Duration::from_secs(5)),
            FinishOutcome::WriterFailed
        );
    }

    #[test]
    fn the_registration_guard_deregisters_and_signals_while_unwinding() {
        let _serial = serial();
        let id = NEXT_WRITER_ID.fetch_add(1, Ordering::Relaxed);
        let (control_tx, _control_rx) = crossbeam_channel::unbounded();
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        ACTIVE_WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ActiveWriter {
                id,
                control: control_tx,
                done: done_rx.clone(),
            });
        assert!(is_registered(id));

        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _registration = WriterRegistration::new(id, done_tx, Arc::new(WriterHealth::new()));
            std::panic::resume_unwind(Box::new("writer dies"));
        }));

        assert!(unwound.is_err());
        assert!(!is_registered(id));
        assert_eq!(done_rx.try_recv(), Ok(WriterExit::Failed));
    }

    // ── How a writer ended ──────────────────────────────────────────────────

    /// The receiving end of a registered writer's exit report.
    fn exit_receiver(id: u64) -> crossbeam_channel::Receiver<WriterExit> {
        ACTIVE_WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.done.clone())
            .unwrap()
    }

    /// What a [`GatedSink`] does on its first write.
    #[derive(Clone, Copy)]
    enum GateAction {
        Panic,
        Fail,
    }

    /// A sink whose first write waits for the gate and then panics or fails, so the
    /// test can read the writer's exit channel before the writer is gone.
    struct GatedSink {
        gate: crossbeam_channel::Receiver<()>,
        action: GateAction,
    }

    impl Write for GatedSink {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            let _ = self.gate.recv();
            match self.action {
                // `resume_unwind` unwinds without running the panic hook.
                GateAction::Panic => std::panic::resume_unwind(Box::new("sink panics")),
                GateAction::Fail => Err(std::io::Error::other("disk full")),
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_writer_that_writes_its_footer_reports_finalized() {
        let _serial = serial();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let writer = BlockWriter::new(Vec::new(), Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        let exit = exit_receiver(id);

        tx.send(short_event(1)).unwrap();
        drop(tx);
        handle.join().unwrap();
        assert_eq!(exit.try_recv(), Ok(WriterExit::Finalized));
    }

    #[test]
    fn a_writer_whose_block_write_fails_reports_failed() {
        let _serial = serial();
        let (header, _) = header_and_first_block_len();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        // Room for the header and nothing else: the block write fails.
        let sink = LimitedSink {
            written: Vec::new(),
            limit: header,
        };
        let writer = BlockWriter::new(sink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        let exit = exit_receiver(id);

        tx.send(short_event(1)).unwrap();
        drop(tx);
        handle.join().unwrap();
        assert_eq!(exit.try_recv(), Ok(WriterExit::Failed));
    }

    /// Spawn a writer on a [`GatedSink`], release the gate and return how it exited.
    fn exit_of_gated_writer(action: GateAction) -> (WriterExit, bool) {
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let (gate_tx, gate_rx) = crossbeam_channel::bounded(1);
        let sink = GatedSink {
            gate: gate_rx,
            action,
        };
        let writer = BlockWriter::new(sink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        let exit = exit_receiver(id);

        gate_tx.send(()).unwrap();
        let panicked = handle.join().is_err();
        drop(tx);
        (exit.try_recv().unwrap(), panicked)
    }

    #[test]
    fn a_writer_whose_header_write_fails_reports_failed() {
        let _serial = serial();
        assert_eq!(
            exit_of_gated_writer(GateAction::Fail),
            (WriterExit::Failed, false)
        );
    }

    #[test]
    fn a_writer_that_panics_reports_failed() {
        let _serial = serial();
        assert_eq!(
            exit_of_gated_writer(GateAction::Panic),
            (WriterExit::Failed, true)
        );
    }

    /// Register a stand-in writer the test controls, so the outcome of
    /// [`finish_recordings`] does not depend on any real writer's timing.
    fn register_stand_in() -> (u64, crossbeam_channel::Sender<WriterExit>) {
        let id = NEXT_WRITER_ID.fetch_add(1, Ordering::Relaxed);
        let (control_tx, _control_rx) = crossbeam_channel::unbounded();
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        ACTIVE_WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ActiveWriter {
                id,
                control: control_tx,
                done: done_rx,
            });
        (id, done_tx)
    }

    #[test]
    fn finish_reports_a_writer_that_failed() {
        let _serial = serial();
        let (ok_id, ok_tx) = register_stand_in();
        let (failed_id, failed_tx) = register_stand_in();
        ok_tx.send(WriterExit::Finalized).unwrap();
        failed_tx.send(WriterExit::Failed).unwrap();

        let outcome = finish_recordings(&empty_recording_swap(), std::time::Duration::from_secs(5));
        deregister_writer(ok_id);
        deregister_writer(failed_id);
        assert_eq!(outcome, FinishOutcome::WriterFailed);
    }

    #[test]
    fn finish_reports_a_writer_that_went_away_without_reporting() {
        let _serial = serial();
        let (id, tx) = register_stand_in();
        drop(tx);

        let outcome = finish_recordings(&empty_recording_swap(), std::time::Duration::from_secs(5));
        deregister_writer(id);
        assert_eq!(outcome, FinishOutcome::WriterFailed);
    }

    #[test]
    fn a_timeout_outranks_a_failed_writer() {
        let _serial = serial();
        let (failed_id, failed_tx) = register_stand_in();
        let (running_id, running_tx) = register_stand_in();
        failed_tx.send(WriterExit::Failed).unwrap();

        let outcome = finish_recordings(
            &empty_recording_swap(),
            std::time::Duration::from_millis(50),
        );
        deregister_writer(failed_id);
        deregister_writer(running_id);
        drop(running_tx);
        assert_eq!(outcome, FinishOutcome::TimedOut);
    }

    #[test]
    fn a_writer_that_failed_and_exited_before_the_wait_is_still_reported() {
        let _serial = serial();
        let (header, _) = header_and_first_block_len();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        // Room for the header only: the block write at the end fails.
        let sink = LimitedSink {
            written: Vec::new(),
            limit: header,
        };
        let writer = BlockWriter::new(sink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        tx.send(short_event(1)).unwrap();

        // The order `finish_recordings` uses: note the writers, then let them close.
        let noted = running_writers();
        drop(tx);
        handle.join().unwrap();
        assert!(!is_registered(id), "the writer has exited and deregistered");

        // Noting the writers after they closed, as the old order did, sees nothing.
        assert!(running_writers().is_empty());
        assert_eq!(
            wait_for_writers(&noted, std::time::Duration::from_secs(5)),
            FinishOutcome::WriterFailed
        );
    }

    #[test]
    fn finish_recordings_reports_a_real_writer_whose_block_write_fails() {
        let _serial = serial();
        let (header, _) = header_and_first_block_len();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let dropped = Arc::new(AtomicU64::new(0));
        let sink = LimitedSink {
            written: Vec::new(),
            limit: header,
        };
        let writer = BlockWriter::new(sink, Arc::clone(&dropped));
        let (_id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        let recording = RecordingHandle {
            tx,
            start: std::time::Instant::now(),
            dropped,
            health: Arc::new(WriterHealth::new()),
        };
        recording.send(short_event(1));
        let swap = empty_recording_swap();
        swap.store(Some(Arc::new(recording)));

        // The swap holds the only sender: clearing it is what lets the writer close.
        let outcome = finish_recordings(&swap, std::time::Duration::from_secs(5));
        handle.join().unwrap();
        assert_eq!(outcome, FinishOutcome::WriterFailed);
    }

    /// A writer on a sink that refuses every write, run to its exit: it fails on its
    /// header, registers nothing for a later wait to find, and is joined.
    fn run_header_failing_writer() -> u64 {
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let sink = LimitedSink {
            written: Vec::new(),
            limit: 0,
        };
        let writer = BlockWriter::new(sink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        drop(tx);
        handle.join().unwrap();
        id
    }

    #[test]
    fn a_writer_that_failed_long_before_the_finish_is_still_reported() {
        let _serial = serial();
        let id = run_header_failing_writer();
        assert!(!is_registered(id));
        assert!(running_writers().is_empty());

        assert_eq!(
            finish_recordings(&empty_recording_swap(), std::time::Duration::from_secs(5)),
            FinishOutcome::WriterFailed
        );
    }

    #[test]
    fn a_failed_writer_is_still_reported_after_a_later_recording_finishes() {
        let _serial = serial();
        run_header_failing_writer();

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("later.frec");
        let swap = empty_recording_swap();
        let (handle, _join) = start_recording(&path, test_metadata(), 64).unwrap();
        handle.send(short_event(5));
        swap.store(Some(Arc::new(handle)));

        assert_eq!(
            finish_recordings(&swap, std::time::Duration::from_secs(10)),
            FinishOutcome::WriterFailed
        );
        // The later recording itself is complete.
        assert_eq!(read_frec_file(&path).total_events, 1);
    }

    #[test]
    fn a_timeout_outranks_an_earlier_failure() {
        let _serial = serial();
        run_header_failing_writer();
        let (running_id, running_tx) = register_stand_in();

        let outcome = finish_recordings(
            &empty_recording_swap(),
            std::time::Duration::from_millis(50),
        );
        deregister_writer(running_id);
        drop(running_tx);
        assert_eq!(outcome, FinishOutcome::TimedOut);
    }

    #[test]
    fn a_writer_caught_midway_through_exiting_is_not_reported_as_finished() {
        let _serial = serial();
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(4);
        let (gate_tx, gate_rx) = crossbeam_channel::bounded(1);
        let sink = GatedSink {
            gate: gate_rx,
            action: GateAction::Fail,
        };
        let writer = BlockWriter::new(sink, Arc::new(AtomicU64::new(0)));
        let (id, handle) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();

        // Stop the writer's guard after the first of its two exit steps.
        let (reached_tx, reached_rx) = crossbeam_channel::bounded(1);
        let (release_tx, release_rx) = crossbeam_channel::bounded(1);
        *GUARD_PAUSE.lock().unwrap() = Some(GuardPause {
            writer: id,
            reached: reached_tx,
            release: release_rx,
        });
        gate_tx.send(()).unwrap();
        reached_rx.recv().unwrap();

        // With the failure counted first, the writer is still registered and not
        // finished. With the registry entry removed first the snapshot would be empty
        // and the count still zero: `AllFinished`.
        let outcome = finish_recordings(
            &empty_recording_swap(),
            std::time::Duration::from_millis(50),
        );
        *GUARD_PAUSE.lock().unwrap() = None;
        release_tx.send(()).unwrap();
        handle.join().unwrap();
        drop(tx);
        assert_ne!(outcome, FinishOutcome::AllFinished);
        assert_eq!(outcome, FinishOutcome::TimedOut);
    }

    // ── Writer health on the handle ─────────────────────────────────────────

    /// Run a real writer thread on `sink` and return a handle to it, with the thread.
    fn recording_on<W: Write + Send + 'static>(
        sink: W,
    ) -> (RecordingHandle, std::thread::JoinHandle<()>) {
        let (_id, handle, join) = recording_with_id_on(sink);
        (handle, join)
    }

    /// [`recording_on`], also returning the writer's registry id.
    fn recording_with_id_on<W: Write + Send + 'static>(
        sink: W,
    ) -> (u64, RecordingHandle, std::thread::JoinHandle<()>) {
        let (tx, rx) = crossbeam_channel::bounded::<RecordingEvent>(8);
        let dropped = Arc::new(AtomicU64::new(0));
        let writer = BlockWriter::new(sink, Arc::clone(&dropped));
        let health = Arc::clone(&writer.health);
        let (id, join) = spawn_writer_thread(writer, test_metadata(), rx, NEVER_IDLE).unwrap();
        (
            id,
            RecordingHandle {
                tx,
                start: std::time::Instant::now(),
                dropped,
                health,
            },
            join,
        )
    }

    /// Stop writer `id`'s registration guard before it deregisters. Returns the
    /// receiver that fires when the guard is stopped and the sender that lets it go.
    fn pause_guard_of(
        id: u64,
    ) -> (
        crossbeam_channel::Receiver<()>,
        crossbeam_channel::Sender<()>,
    ) {
        let (reached_tx, reached_rx) = crossbeam_channel::bounded(1);
        let (release_tx, release_rx) = crossbeam_channel::bounded(1);
        *GUARD_PAUSE.lock().unwrap() = Some(GuardPause {
            writer: id,
            reached: reached_tx,
            release: release_rx,
        });
        (reached_rx, release_tx)
    }

    /// Let a guard stopped by [`pause_guard_of`] continue.
    fn release_guard(release: &crossbeam_channel::Sender<()>) {
        *GUARD_PAUSE.lock().unwrap() = None;
        release.send(()).unwrap();
    }

    /// A wake that counts its runs.
    fn counting_wake() -> (Arc<std::sync::atomic::AtomicUsize>, Box<dyn Fn() + Send>) {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&runs);
        (
            runs,
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    /// Drop the handle so the writer finishes, and wait for it. Returns the final
    /// health, read from the state the handle shared.
    fn finish_and_read(
        handle: RecordingHandle,
        join: std::thread::JoinHandle<()>,
    ) -> RecordingHealth {
        let health = Arc::clone(&handle.health);
        drop(handle);
        let _ = join.join();
        health.state()
    }

    #[test]
    fn a_recording_that_writes_normally_stays_writing_through_a_finish() {
        let _serial = serial();
        let (handle, join) = recording_on(Vec::new());
        handle.send(short_event(1));
        assert_eq!(handle.health(), RecordingHealth::Writing);
        assert_eq!(finish_and_read(handle, join), RecordingHealth::Writing);
    }

    #[test]
    fn a_header_write_failure_makes_the_recording_failed() {
        let _serial = serial();
        let (gate_tx, gate_rx) = crossbeam_channel::bounded(1);
        let (id, handle, join) = recording_with_id_on(GatedSink {
            gate: gate_rx,
            action: GateAction::Fail,
        });
        let (reached, release) = pause_guard_of(id);
        gate_tx.send(()).unwrap();
        reached.recv().unwrap();

        // The registration guard has not run its own mark yet: only the header
        // failure point can have made the recording failed.
        assert_eq!(handle.health(), RecordingHealth::Failed);
        release_guard(&release);
        assert_eq!(finish_and_read(handle, join), RecordingHealth::Failed);
    }

    #[test]
    fn a_block_write_failure_on_the_failing_after_header_helper_keeps_the_writer_running() {
        let _serial = serial();
        let (handle, mut join) = start_recording_failing_after_header(test_metadata(), 8).unwrap();
        assert_eq!(handle.health(), RecordingHealth::Writing);
        handle.send(short_event(1));
        // The flush is acknowledged after the block write has failed.
        flush_active_recordings(std::time::Duration::from_secs(10));

        assert_eq!(handle.health(), RecordingHealth::Failed);
        let health = Arc::clone(&handle.health);
        let writer_exits = running_writers();
        assert_eq!(writer_exits.len(), 1, "the writer is still registered");
        assert!(
            writer_exits[0].try_recv().is_err(),
            "the writer has not exited while a sender is alive"
        );
        drop(handle);
        join.join();
        assert_eq!(health.state(), RecordingHealth::Failed);
        assert!(running_writers().is_empty());
    }

    #[test]
    fn a_block_write_failure_makes_the_recording_failed_while_the_writer_still_runs() {
        let _serial = serial();
        let (header, _) = header_and_first_block_len();
        let (handle, join) = recording_on(LimitedSink {
            written: Vec::new(),
            limit: header,
        });
        handle.send(short_event(1));
        // The flush is acknowledged after the block write has failed.
        flush_active_recordings(std::time::Duration::from_secs(10));

        assert_eq!(handle.health(), RecordingHealth::Failed);
        assert!(
            !join.is_finished(),
            "the writer keeps running after a block failure"
        );
        assert_eq!(finish_and_read(handle, join), RecordingHealth::Failed);
    }

    #[test]
    fn a_finalize_failure_makes_the_recording_failed() {
        let _serial = serial();
        let (header, first_block_end) = header_and_first_block_len();
        assert!(header < first_block_end);
        // Room for the header and the first block, but not the seek index and footer.
        let (id, handle, join) = recording_with_id_on(LimitedSink {
            written: Vec::new(),
            limit: first_block_end,
        });
        for ts in 0..3 {
            handle.send(output_event(ts, 4));
        }
        flush_active_recordings(std::time::Duration::from_secs(10));
        assert_eq!(
            handle.health(),
            RecordingHealth::Writing,
            "the block fit, so nothing has failed yet"
        );

        let (reached, release) = pause_guard_of(id);
        let health = Arc::clone(&handle.health);
        drop(handle);
        reached.recv().unwrap();
        // The footer write has failed, and the guard has not run its own mark yet.
        assert_eq!(health.state(), RecordingHealth::Failed);
        release_guard(&release);
        let _ = join.join();
    }

    #[test]
    fn a_writer_panic_makes_the_recording_failed() {
        let _serial = serial();
        let (handle, join) = recording_on(PanickingSink);
        let health = Arc::clone(&handle.health);
        drop(handle);
        assert!(join.join().is_err(), "the writer thread must have panicked");
        assert_eq!(health.state(), RecordingHealth::Failed);
    }

    #[test]
    fn a_wake_registered_before_the_failure_runs_exactly_once() {
        let _serial = serial();
        let (gate_tx, gate_rx) = crossbeam_channel::bounded(1);
        let (handle, join) = recording_on(GatedSink {
            gate: gate_rx,
            action: GateAction::Fail,
        });
        let (runs, wake) = counting_wake();
        handle.wake_on_failure(wake);
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        gate_tx.send(()).unwrap();
        // The header failure marks the recording, and the exiting guard marks it again.
        let _ = join.join();
        assert_eq!(handle.health(), RecordingHealth::Failed);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_wake_registered_after_the_failure_runs_at_once_and_exactly_once() {
        let _serial = serial();
        let (handle, join) = recording_on(LimitedSink {
            written: Vec::new(),
            limit: 0,
        });
        let health = Arc::clone(&handle.health);
        let _ = join.join();
        assert_eq!(health.state(), RecordingHealth::Failed);

        let (runs, wake) = counting_wake();
        handle.wake_on_failure(wake);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // A later mark does not run it again.
        health.mark_failed();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_wake_that_panics_does_not_take_the_writer_down_or_delay_its_exit_report() {
        let _serial = serial();
        let (gate_tx, gate_rx) = crossbeam_channel::bounded(1);
        let (id, handle, join) = recording_with_id_on(GatedSink {
            gate: gate_rx,
            action: GateAction::Fail,
        });
        let exit = exit_receiver(id);
        handle.wake_on_failure(Box::new(|| {
            std::panic::resume_unwind(Box::new("the wake panics"));
        }));

        gate_tx.send(()).unwrap();
        assert!(
            join.join().is_ok(),
            "a header failure ends the writer normally, even with a panicking wake"
        );
        assert_eq!(handle.health(), RecordingHealth::Failed);
        assert!(!is_registered(id));
        assert_eq!(exit.try_recv(), Ok(WriterExit::Failed));
    }

    #[test]
    fn a_second_wake_replaces_one_that_has_not_run() {
        let health = WriterHealth::new();
        let (first_runs, first) = counting_wake();
        let (second_runs, second) = counting_wake();
        health.register_wake(first);
        health.register_wake(second);
        health.mark_failed();
        health.mark_failed();
        assert_eq!(first_runs.load(Ordering::SeqCst), 0);
        assert_eq!(second_runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failing_recording_reports_failed_without_creating_a_file() {
        let _serial = serial();
        let (handle, mut join) = start_failing_recording(test_metadata(), 8).unwrap();
        let health = Arc::clone(&handle.health);
        drop(handle);
        join.join();
        assert_eq!(health.state(), RecordingHealth::Failed);
        assert_eq!(FAILED_WRITERS.load(Ordering::Acquire), 1);
    }

    #[test]
    fn a_footer_failure_is_visible_on_the_join_handle_only_after_the_join() {
        let _serial = serial();
        let (handle, mut join) = start_recording_failing_at_footer(test_metadata(), 8).unwrap();
        handle.send(short_event(1));
        flush_active_recordings(std::time::Duration::from_secs(10));
        assert_eq!(
            handle.health(),
            RecordingHealth::Writing,
            "the header and the block were written"
        );
        assert_eq!(join.health(), RecordingHealth::Writing);

        let health = Arc::clone(&handle.health);
        drop(handle);
        join.join();

        assert_eq!(health.state(), RecordingHealth::Failed);
        assert_eq!(join.health(), RecordingHealth::Failed);
    }

    #[test]
    fn a_held_writer_takes_nothing_and_writes_nothing_until_let_go_then_writes_a_whole_file() {
        let _serial = serial();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("held.frec");
        let (handle, mut join, hold) = start_recording_held(&path, test_metadata(), 1).unwrap();
        let first = EventPayload::PaneClose { pane_id: 1 };

        assert_eq!(handle.try_emit(first.clone()), EventQueued::Queued);
        assert_eq!(
            handle.try_emit(EventPayload::PaneClose { pane_id: 2 }),
            EventQueued::Dropped
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);

        drop(hold);
        drop(handle);
        join.join();

        let parsed = parse_recording(&path).unwrap();
        let payloads: Vec<EventPayload> = parsed
            .events
            .into_iter()
            .map(|event| event.payload)
            .collect();
        assert_eq!(payloads, vec![first]);
        assert_eq!(parsed.dropped_events, 1);
    }

    #[test]
    fn a_held_file_takes_a_release_to_write() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("held.bin");
        let (release, released) = crossbeam_channel::bounded(1);
        // A queued message lets the write through as a dropped sender would, and
        // whether it was taken shows that the write waited for a release.
        release.send(()).unwrap();
        let mut held = HeldFile {
            file: std::fs::File::create(&path).unwrap(),
            released: released.clone(),
        };

        held.write_all(b"held").unwrap();

        assert!(released.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), b"held");
    }

    #[cfg(unix)]
    #[test]
    fn recording_to_the_null_device_starts_and_finishes_without_failing() {
        let _serial = serial();
        let (handle, mut join) =
            start_recording(std::path::Path::new("/dev/null"), test_metadata(), 8).unwrap();
        handle.send(short_event(1));
        drop(handle);
        join.join();
        assert_eq!(join.health(), RecordingHealth::Writing);
    }

    #[test]
    fn a_new_recording_after_a_failed_one_is_writing() {
        let _serial = serial();
        let (failed, mut failed_join) = start_failing_recording(test_metadata(), 8).unwrap();
        let failed_health = Arc::clone(&failed.health);
        drop(failed);
        failed_join.join();
        assert_eq!(failed_health.state(), RecordingHealth::Failed);

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("after-failure.frec");
        let (handle, mut join) = start_recording(&path, test_metadata(), 8).unwrap();
        assert_eq!(handle.health(), RecordingHealth::Writing);
        handle.send(short_event(1));
        let health = Arc::clone(&handle.health);
        drop(handle);
        join.join();
        assert_eq!(health.state(), RecordingHealth::Writing);
    }
}
