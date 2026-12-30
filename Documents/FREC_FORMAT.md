# FREC Recording Format

Reference for the Freminal recording format, produced by
`freminal --recording-path <file>` (or the `toggle_recording` action) and
consumed by `sequence_decoder.py` and any third-party analysis tooling.

The application writes **version 3** (zlib-compressed event blocks). Version 2
(raw event records) is still read: by the Rust parser
(`freminal_terminal_emulator::recording::parse_recording`) and by
`sequence_decoder.py`. Version 1 is no longer written or parsed by the
application; `sequence_decoder.py` still decodes it.

| Version | Written by the app | Rust reader | `sequence_decoder.py` |
| ------- | ------------------ | ----------- | --------------------- |
| 1       | no                 | no          | yes                   |
| 2       | no                 | yes         | yes                   |
| 3       | yes                | yes         | yes                   |

Recording is always compiled into the binary (no feature gate); it is activated
at runtime via `--recording-path` or the `toggle_recording` action.

---

## File Structure (v3)

```text
┌──────────────────────────────────────────────────────┐
│ File Header                                           │
│   [0..4]   Magic: b"FREC"                             │
│   [4]      Version: 0x03                              │
│   [5..9]   Flags: u32 LE (must be 0x00000001)         │
│   [9..13]  Metadata length: u32 LE                    │
│   [13..]   Metadata: MessagePack (named fields)       │
├──────────────────────────────────────────────────────┤
│ Event Region: a sequence of blocks                    │
│   Block 0: stored_len u32 LE, raw_len u32 LE, zlib    │
│   Block 1: ...                                        │
│   ...                                                 │
├──────────────────────────────────────────────────────┤
│ Seek Index (written at finalization)                  │
│   Entry count: u64 LE                                 │
│   Per entry (16 bytes): timestamp_us u64, offset u64  │
├──────────────────────────────────────────────────────┤
│ Footer (36 bytes)                                     │
│   [0..8]   Seek index offset: u64 LE                  │
│   [8..16]  Total duration: u64 LE (microseconds)      │
│   [16..24] Total events: u64 LE                       │
│   [24..32] Dropped events: u64 LE                     │
│   [32..36] Magic: b"FREC" (for reverse scanning)      │
└──────────────────────────────────────────────────────┘
```

All integers are little-endian. The fixed part of the header is 13 bytes; the
metadata follows it immediately and the event region follows the metadata.

### Flags

`Flags` is a bit set. Bit 0 (`0x00000001`) means "the event region is a
sequence of zlib-compressed blocks". A v3 file always has exactly this value:
readers reject a v3 file with bit 0 clear or with any other bit set. In v2 the
field is reserved and ignored.

### Blocks

Each block is:

```text
[0..4]   u32 LE   stored_len   (bytes of the zlib stream that follow)
[4..8]   u32 LE   raw_len      (bytes the stream inflates to)
[8..]    stored_len bytes: one zlib stream (RFC 1950 wrapper around deflate)
```

The block header is 8 bytes. Rules:

- A block inflates to **whole event records** (see "Event Stream"). A record
  never straddles a block boundary.
- `raw_len` is **exact**: the stream must inflate to exactly `raw_len` bytes.
  A shorter or longer result is an error.
- The zlib stream must **consume exactly `stored_len` bytes**. A stream that
  ends before `stored_len` (trailing data) is an error, as is a corrupt or
  truncated stream.
- `raw_len` must not exceed **144 MiB** (150,994,944 bytes). One event can
  carry a paste of up to 64 MiB, and the payload's byte fields are MessagePack
  arrays of integers (see "Payload encoding"), where every byte of 0x80 or
  above takes 2 bytes, so a 64 MiB paste can encode to about 128 MiB before
  framing.
- A block holds at least one event. The writer never writes an empty block, and
  the Rust parser rejects one (a block with no events has no first event for its
  seek entry to name).
- Blocks follow each other with no padding; the event region ends where the
  seek index begins (footer field `seek index offset`).

The writer compresses every block with zlib level 1. A faster compressor keeps
the bounded event channel from filling under a flood of output, which would
cost more in dropped events than the extra bytes on disk.

### When the writer closes a block

The writer buffers raw records and closes the open block (compress, write,
flush) when any of these happens:

- An event arrives whose timestamp is at least 1 second (1,000,000 us) past the
  timestamp of the block's first event. That event starts the next block.
- The open block would exceed 1 MiB of raw records with the next event, or
  reaches 1 MiB. An event whose record is itself larger than 1 MiB gets a block
  of its own (up to the 144 MiB limit).
- No event has arrived for 1 second of wall time (an idle tick).
- A flush is requested (see "Crashes, panics and normal exit").
- The recording is finalized.

Every closed block is flushed to the file, so a crash loses at most the open
block. An event whose record is larger than 144 MiB, or that cannot be encoded,
is not written and is counted as dropped.

If writing to the file fails (a full disk, for example), the writer stops
writing. It counts the events of the block that was open, and every event that
arrives afterwards, as dropped, and it writes no seek index or footer. The file
is then a footer-less recording that ends with the last complete block,
possibly followed by part of the block that was being written when the failure
happened.

### Seek Index (v3)

The index has one entry per block: `timestamp_us` is the timestamp of the
block's first event (microseconds from recording start) and `file_offset` is
the byte offset, from the start of the file, of the block **header**. The
index starts at the footer's `seek index offset` and ends where the footer
begins. It lets a tool jump to a block without inflating the blocks before it.
Freminal itself does not replay recordings.

### Footer (v3)

36 bytes at the end of the file, laid out above. `total duration` is the
timestamp of the last event; `total events` counts the events in the blocks
that were written to the file; `dropped events` counts events that were never
stored: an event the PTY or GUI thread could not queue because the writer's bounded channel was full,
and an event the writer refused because it was too large or could not be
encoded. The footer magic permits reverse scanning to locate the index.

---

## Version 2

Version 2 differs from version 3 in three ways:

- `Version` is `0x02`, and `Flags` is reserved and ignored.
- There are no blocks: the event region is the event records back to back,
  uncompressed.
- The footer is 28 bytes: the first three fields above and the magic, with no
  `dropped events` field. A v2 recording has no dropped-event count.

The seek index has the same shape (an entry count, then 16-byte entries of
`timestamp_us` and `file_offset`). Its entries point at event records: the
first event, then each event whose timestamp is at least 1 second past the
previous entry's, with `file_offset` the offset of that record's header. The
metadata and the event records are identical in v2 and v3.

---

## Crashes, panics and normal exit

The seek index and footer are written only when a recording is finalized.

- **Normal exit.** The application drops its recording handles and waits for
  the writers to finalize, up to 2 seconds in total (one shared deadline, not
  2 seconds each). A normally quit recording is complete: it has the seek index
  and footer.
- **Crash or kill.** Every closed block is already on disk, so the file keeps
  everything up to the last closed block. That can be up to about 2 seconds of
  events behind: a block spans at most 1 second, and the idle rule can add up to
  another second before the open block is closed. The file has no footer.
- **Panic.** A panic matters only if it ends the process. A panic on a pane
  thread unwinds that thread, the recording continues, and it gets its footer at
  quit. When the process is going down, a panic hook asks each writer to close
  and flush its open block: it writes the open block, drains only the events
  that were already queued, and waits up to 500 ms in total. It does nothing
  when the panic is on the writer thread itself or when the writer registry is
  busy. The file has no footer.
- **Fatal-error exit.** The application ends with `std::process::exit` in a few
  fatal paths (for example the Exit button shown when the shell fails to
  start, and font-manager failures). These paths finish recordings like a
  normal exit: the open block, seek index and footer are written, but only if
  every recording handle is released within the same shared 2-second bound.
  If a handle is held elsewhere, the file ends like a crash, after its last
  closed block. When the exit path cannot reach the recording handles (no
  recording swap was registered), it only flushes the open block, so the file
  has no footer.

A footer-less v3 file is not accepted by the Rust parser, which requires the
footer and index. `sequence_decoder.py` decodes it block by block, up to the
last complete block, and warns about the truncation; with `--raw-pty` it
treats a footer-less v3 file as truncated even when it ends exactly on a block
boundary. Readers must never trust any length in the file before checking it
against the bytes actually present.

---

## Reader Limits

Every length, count and offset in a file is untrusted. The Rust parser
bounds each against the bytes that are present before allocating, and for v3:

- A block declaring `raw_len` above 144 MiB is rejected before it is inflated.
- The sum of all blocks' `raw_len` is limited (default 1 GiB,
  `DEFAULT_MAX_TOTAL_RAW_LEN`, configurable through `ParseLimits`); a file
  above it is rejected before the offending block is inflated.
- Inflation stops one byte past `raw_len`, so a compression bomb cannot expand
  beyond these caps.
- MessagePack nesting is limited to 128 levels (`MAX_NESTING_DEPTH`) in the
  header and in every event, which bounds the stack a pane tree can use. That is
  room for 119 nested splits in the header and 121 in a `WindowLayout`.
- `total events` in the footer must equal the number of events parsed, and the
  seek index must have exactly one entry per block, in order, with each
  `file_offset` the offset of that block's header and each `timestamp_us` the
  timestamp of the block's first event. The seek index must end exactly where
  the footer begins, and each record's `event_type` byte must match its
  payload's variant. A file that disagrees is rejected.

The total budget limits **decompressed bytes, not memory**: a small record
expands into a larger in-memory event once parsed, so memory use can exceed the
budget. The default is also below what the writer can produce in a very long
session, so a legitimate recording can exceed it; raise it through
`ParseLimits` for such files.

`sequence_decoder.py` applies the same per-block limit and has no total limit:
it inflates one block at a time, which already bounds its memory.

### Decoder leniency

`sequence_decoder.py` is a diagnostic tool and is deliberately more lenient than
the Rust reader. The intended differences:

- It streams the events before a bad block and only then reports the error and
  exits with status 1; the Rust parser returns the error and no events.
- It decodes a footer-less file (a crash) up to the first incomplete or invalid
  block and reports that as truncation. With a valid footer, an incomplete or
  invalid block is an error.
- It does not validate the seek index or the footer's `total events`, and it
  accepts an empty block (`raw_len` 0 with an empty zlib stream).
- It tolerates event payloads that do not decode (they are shown as raw hex) and
  trusts the type byte of each record.
- Its nesting limit is the MessagePack library's, not 128. A header nested past it
  is an error; an event is shown as raw hex, and `--summary` counts the layouts it
  could not read.

---

## Metadata Block

Serialized as MessagePack (`rmp_serde`, `to_vec_named`: structs are maps with
field names, so readers can ignore fields they do not know). It is present
immediately after the fixed header.

```rust
struct RecordingMetadata {
    freminal_version: String,           // e.g. "0.7.0"
    created_at: u64,                    // Unix epoch seconds
    term: String,                       // e.g. "xterm-freminal"
    initial_topology: TopologySnapshot, // window/tab/pane tree at recording start (empty with --recording-path)
    scrollback_limit: u32,
}

struct TopologySnapshot {
    windows: Vec<WindowSnapshot>,
}

struct WindowSnapshot {
    window_id: u32,
    position: Option<(i32, i32)>,       // x, y in pixels (None if unknown/Wayland)
    size: (u32, u32),                   // width, height in pixels
    tabs: Vec<TabSnapshot>,
    active_tab: u32,                    // tab_id
}

struct TabSnapshot {
    tab_id: u32,
    window_id: u32,
    pane_tree: PaneTreeSnapshot,
    active_pane: u32,                   // pane_id
    zoomed_pane: Option<u32>,           // pane_id
}

struct PaneTreeSnapshot {
    node: PaneNodeSnapshot,
}

enum PaneNodeSnapshot {
    Leaf {
        pane_id: u32,
        cols: u32,
        rows: u32,
        cwd: Option<String>,
        shell: Option<String>,
        title: String,
    },
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<PaneNodeSnapshot>,
        second: Box<PaneNodeSnapshot>,
    },
}
```

`term` records the `TERM` that the `[shell] term` setting resolves to (the platform
default, `xterm-freminal` or `xterm-256color` on Windows, when it is unset), the same
value XTGETTCAP `TN` reports. There is one header per recording, so a `TERM` set in an
individual pane's or layout's `env` table is not reflected there.

The initial topology captures the window/tab/pane tree at recording start. A
recording toggled on from a running session (the `toggle_recording` action)
snapshots the live tree. A recording started with `--recording-path` begins
before any window exists, so its initial topology is empty and the windows
arrive as `WindowCreate` events. Later changes arrive as `WindowLayout` events,
which hold the same `WindowSnapshot` as the header (see "Following the layout").

`direction` is `Horizontal` when `first` is to the left of `second`, and
`Vertical` when `first` is above `second`. `ratio` is the share of the space
that `first` gets. `shell` is always null, and so is `cwd` in a `WindowLayout`.

---

## Event Stream

Event records are the same in v2 and v3. In v2 they follow the metadata back
to back; in v3 they are the content of the inflated blocks. Each record has a
common fixed-size header followed by a variable-length payload:

```text
[0..8]   u64 LE   timestamp_us (elapsed from recording start)
[8]      u8       event_type
[9..13]  u32 LE   payload_length
[13..]   payload  (MessagePack, event_type-specific)
```

### Payload encoding

The payload is `rmp_serde::to_vec_named` of the event enum, which is externally
tagged: a one-entry map from the variant name to a map of field names to
values, for example `{"PaneClose": {"pane_id": 0}}`. The `event_type` byte
repeats the variant. Byte fields (`data`, `encoded`) are `Vec<u8>`, which
`rmp_serde` writes as a MessagePack **array of integers**, not as a `bin`
value; a unit enum value such as a split direction is its variant name as a
string.

### Event Types

| Type ID | Name            | Payload                                                                                  | Written                        |
| ------- | --------------- | ---------------------------------------------------------------------------------------- | ------------------------------ |
| 0x01    | PtyOutput       | pane_id: u32, data: [u8]                                                                 | yes                            |
| 0x02    | PtyInput        | pane_id: u32, data: [u8]                                                                 | yes                            |
| 0x03    | PaneResize      | pane_id: u32, cols: u32, rows: u32                                                       | yes                            |
| 0x04    | WindowResize    | window_id: u32, width_px: u32, height_px: u32                                            | defined, not currently written |
| 0x08    | PaneClose       | pane_id: u32                                                                             | yes                            |
| 0x0C    | ThemeChange     | theme_name: String                                                                       | defined, not currently written |
| 0x0D    | KeyboardInput   | window_id: u32, pane_id: u32, key_name: String, modifiers: u8, encoded: [u8]             | yes                            |
| 0x0E    | MouseMove       | window_id: u32, pane_id: u32, x: u32, y: u32, coalesced_count: u32                       | yes                            |
| 0x0F    | MouseButton     | window_id: u32, pane_id: u32, button: u8, pressed: bool, x: u32, y: u32                  | yes                            |
| 0x10    | MouseScroll     | window_id: u32, pane_id: u32, delta_x: f32, delta_y: f32                                 | yes                            |
| 0x11    | WindowCreate    | window_id: u32, width_px: u32, height_px: u32, x: i32, y: i32                            | yes                            |
| 0x12    | WindowClose     | window_id: u32                                                                           | yes                            |
| 0x13    | WindowFocus     | window_id: u32, focused: bool                                                            | defined, not currently written |
| 0x14    | ClipboardPaste  | pane_id: u32, data: [u8]                                                                 | defined, not currently written |
| 0x15    | BellEvent       | pane_id: u32, bell_type: u8                                                              | defined, not currently written |
| 0x16    | SelectionEvent  | pane_id: u32, start_row: u32, start_col: u32, end_row: u32, end_col: u32, is_block: bool | yes                            |
| 0x17    | WindowMove      | window_id: u32, x: i32, y: i32                                                           | defined, not currently written |
| 0x18    | WindowLayout    | window: WindowSnapshot (see "Metadata Block")                                            | yes                            |
| 0x19    | TerminalReset   | pane_id: u32                                                                             | yes                            |
| 0x1A    | ScrollbackClear | pane_id: u32                                                                             | yes                            |

The numbers 0x05, 0x06, 0x07, 0x09, 0x0A and 0x0B are **reserved** and must not
be used again. They were `TabCreate`, `TabClose`, `PaneSplit`, `FocusChange`,
`ZoomToggle` and `TabSwitch`, which no version of Freminal ever wrote;
`WindowLayout` covers what they were meant for.

### Adding event types

A new event type takes the next free number and does **not** change the format
version: every record gives its own length, so a reader can step over a type it
does not know. `sequence_decoder.py` prints such an event as `Unknown(0x..)` with
its contents. The Rust parser is strict and rejects a file that holds a type it
does not know, so an older build of it cannot read a recording made by a newer
Freminal.

### Following the layout

A `WindowLayout` event is one window's whole layout as it is after a change:
its tabs in order, the active tab, each tab's split tree with ratios, and its
focused and zoomed pane. To follow the layout, replace the tree held for that
window with the one in the event. Nothing has to be worked out from the event
before it.

- **When it is written.** At the end of a frame in which any of those things
  changed, and for every window when a recording starts. A recording started
  from a running session therefore begins with a layout of each window that
  repeats its header.
- **It is the result, not the cause.** The file does not say whether a split came
  from a key, a menu or a saved layout. A change that is undone within the same
  frame is not recorded at all.
- **Output can come first.** Output is recorded as it is read and the layout at
  the end of the frame, so events for a new pane can precede the layout that
  names it, by up to a frame. A reader must accept events for a pane it does not
  know yet.
- **Sizes.** A change of size alone writes no layout. `PaneResize` is the
  authority on a pane's size: it is written once when the pane starts, before any
  of its output, and after every resize, with the size the terminal then has.
  The sizes in a layout are the last ones asked for. A pane that was already
  open when the recording started has no `PaneResize` until it is next resized;
  until then its size is the one in the header.
- **A closed pane.** `PaneClose` follows the layout the pane is no longer in.
  That event can be dropped like any other and is not written again, so a pane
  that is in no tab of its window's newest layout is closed, with or without it.
  When a whole window closes there is only its `WindowClose`.
- **Dropped layouts.** A layout that found the queue full is written again at the
  next opportunity. Each failed attempt counts as one dropped event.
- **Not recorded:** tab groups, names given to tabs, and changes to a pane's title
  or directory alone.

### Event Design Notes

The types marked "defined, not currently written" are part of the format, and
decoders must accept them, but the application does not emit them today. A
paste reaches the recording as `PtyInput`, not `ClipboardPaste`.

- **PtyOutput (0x01)** is the primary data event — PTY read data tagged with a
  pane ID. All other events are metadata/context around the PTY byte stream.
- **PtyInput (0x02)** records bytes sent TO the PTY. Exists for diagnostics —
  correlating what the user typed with what the terminal produced.
- **KeyboardInput (0x0D)** records the human-readable key name (e.g. `Ctrl+C`,
  `Enter`, `Alt+F4`) plus the raw encoded bytes sent to the PTY. This enables
  correlating a `PtyInput` event with the keypress that generated it — the
  `key_name` field is the human-readable form, `encoded` is the raw bytes (which
  will also appear as a `PtyInput` event for the target pane).
- **TerminalReset (0x19)** and **ScrollbackClear (0x1A)** mark the user's Reset
  Terminal and Clear Scrollback at their place in the pane's output. Neither
  comes from the program, so without them the output alone does not explain the
  screen that follows. A reset in a pane whose program has already ended does
  nothing, and is not recorded.
- **Text Freminal prints itself is not recorded.** When a program ends and its pane
  is kept open, the notice saying how it ended is on the screen but not in the
  file, because it is not output of the program.
- **MouseMove (0x0E)** is written for every mouse move; it is not debounced.
  `coalesced_count` is reserved for counting the raw moves folded into one
  write by a future debounce, and is currently always `1`.
- **WindowCreate/WindowClose (0x11/0x12)** track window lifecycle. Pane events that
  carry no `window_id` belong to the window whose layout holds the pane.
- **SelectionEvent (0x16)** records text selection for clipboard copy.
- **WindowMove (0x17)** is defined for window position changes (which would be
  a no-op on Wayland, where position is compositor-managed) but is not
  currently written.

---

## ID Assignment

`winit::window::WindowId` is opaque and not serializable. The recording system
assigns its own monotonically increasing `u32` window IDs at recording time. A
mapping from `winit::window::WindowId` → `u32` is maintained by the recording
writer. The first window gets ID 0, subsequent windows get incrementing IDs.

`TabId` and `PaneId` are `u64` internally but are recorded as `u32`
(sufficient for any practical session — 4 billion panes).

---

## Security

A recording contains everything typed in the recorded panes and everything the
programs printed, so the file is treated as sensitive.

- **Compression is not encryption.** Blocks are zlib-compressed only to save
  space; anyone with the file can inflate them.
- **File permissions.** On Unix the file is created with mode `0600` (owner
  read/write only). If the path already exists with wider permissions it is
  tightened to `0600` before being truncated. On Windows the file is created
  with the default security descriptor, so it inherits the ACL of its
  directory; this is documented behaviour and is not changed.
- **Events can be dropped, and are counted.** If a pane produces events faster
  than the writer can store them, the recorder drops events rather than block
  the terminal. The number dropped is stored in the v3 footer
  (`dropped events`); a recording with a non-zero count is incomplete, and a
  reader should say so.
- **Input is recorded verbatim, except while echo is off.** Keystrokes,
  pastes, and PTY input are recorded as typed, with one exception: while the
  pane's terminal echo is off (the same signal that drives the password lock
  icon), their content is replaced. The event itself, its timing, and its
  modifiers are kept so the recording stays useful for timing analysis.

  | Event type       | While echo is off                                   |
  | ---------------- | --------------------------------------------------- |
  | `KeyboardInput`  | `key_name` is `"<redacted>"` and `encoded` is empty |
  | `ClipboardPaste` | `data` is empty                                     |
  | `PtyInput`       | `data` is empty                                     |

  An empty payload is valid in the format; no format version change is
  involved.

  The redaction has limits, so do not treat a recording as free of typed
  secrets:

  - **Only a specific terminal state is detected.** "Echo is off" means the
    PTY's termios has `ECHO` cleared while `ICANON` is still set, sampled
    after each burst of PTY output. Prompts that read in raw mode
    (`ICANON` cleared) are not detected, for example `pinentry-curses` and
    readline-based prompts that mute their own echo. Line editors such as zsh
    ZLE and bash readline also run with `ICANON` cleared, which is why they
    are deliberately not treated as password prompts.
  - **Unix only.** Windows (ConPTY) has no termios API, so echo is never
    reported off and Windows recordings are never redacted.
  - **Timing is kept.** A redacted event still has its timestamp, so the
    recording reveals the length of a typed password and its inter-key
    timing.

- **Output is recorded in full.** `PtyOutput` is never redacted, so anything a
  program prints (tokens, secrets echoed by a command, and so on) appears in
  the recording.
- **Inflation is bounded.** See "Reader Limits": a hostile file cannot make the
  Rust parser inflate past the per-block cap or the total budget, and every
  length is checked against the bytes present before it is used. The budget
  counts decompressed bytes, not memory: the decoded events can take more
  memory than the budget, so a caller reading untrusted files should choose
  the budget with that in mind.

---

## Analysis Tool

`sequence_decoder.py` at the repository root is the canonical tool for
analyzing FREC recordings. It reads v1, v2 and v3. For v3, `--summary` also
reports the block count, stored and raw byte totals, and the dropped-event
count. For any version with a header it also prints the layout of each window in
it, and the last recorded layout of each window. `cargo xtask test-decoder` runs
its tests. Agents working with recording files MUST use this tool rather than
writing ad-hoc parsers. See `agents.md` under "FREC Recording Analysis" for
usage.

If the decoder lacks a feature needed for the current task, extend the decoder
rather than working around it.
