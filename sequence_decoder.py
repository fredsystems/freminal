#!/usr/bin/env python3

# A helper script to evaluate terminal session recordings.
#
# Supports FREC v1 (legacy), FREC v2 and FREC v3 (current) formats.
#
# FREC v1 format:
#   Header: b"FREC" + version byte (0x01)
#   Frame:  [u64 LE timestamp_us] [u32 LE data_length] [data bytes]
#
# FREC v2 format:
#   Header: b"FREC" + version (0x02) + flags (u32 LE) + metadata_len (u32 LE) + metadata (msgpack)
#   Events: [u64 LE timestamp_us] [u8 event_type] [u32 LE payload_len] [payload (msgpack)]
#   Seek index: [u64 LE entry_count] + entries (16 bytes each)
#   Footer: [u64 LE seek_index_offset] [u64 LE total_duration_us] [u64 LE total_events] [4B magic]
#
# FREC v3 format (current writer output):
#   Header: as v2, but Flags must be exactly 1 (deflate blocks); anything else is rejected.
#   Event region: a sequence of blocks, each
#     [u32 LE stored_len] [u32 LE raw_len] [stored_len bytes: zlib stream (RFC 1950)]
#   Each block inflates to exactly raw_len bytes (at most 144 MiB) of whole v2 event
#   records. A record never straddles a block boundary.
#   Seek index: as v2.
#   Footer: [u64 LE seek_index_offset] [u64 LE total_duration_us] [u64 LE total_events]
#           [u64 LE dropped_events] [4B magic]   (36 bytes; v2's footer is 28 bytes)
#   A file with no valid footer (a crash) is decoded block by block up to the first
#   incomplete or invalid block, which is reported as truncation. With a valid footer,
#   an incomplete or invalid block is an error.
#
# Events (v2 and v3):
#   A WindowLayout event carries one window's tabs and panes as they are after a
#   change, and is printed on one line:
#     window=0 size=1200x800 position=10,20 tab 0 (active): [0.500 A | B]; tab 1: C
#   `[ratio first | second]` is a split with the panes side by side,
#   `[ratio first / second]` one with a pane above the other. A pane is
#   `pane ID COLSxROWS`; `*` marks its tab's focused pane, and `zoomed=ID` ends
#   a tab that has a zoomed pane. A layout payload of any other shape is printed
#   as key=value pairs.
#   --summary prints a header topology that is not a list of window maps as
#   "Windows: unreadable: VALUE".
#   A pane's output, resizes, reset or close can come before any layout names
#   the pane: output is recorded as it is read, the layout only at the end of the
#   frame, so a new pane's first events can lead by up to a frame. They decode
#   like any other pane's events.
#   --pane N shows a layout only if pane N is in it.
#   --summary also prints the layout of each window of the header, and the last
#   recorded layout of each window that had one.
#   A header whose metadata is not a MessagePack map is rejected.
#   A byte field (data, encoded) that does not hold bytes is printed as it is.
#   --raw-pty skips such a PtyOutput, warns on stderr, and exits 1.
#
# This decoder is deliberately more lenient than the Rust reader: it streams the
# events before a bad block and then fails, decodes footer-less files, does not
# validate the seek index or the footer's event count, and tolerates payloads that
# do not decode.
#
# Usage:
#   python3 sequence_decoder.py --recording-path=path/to/file
#   python3 sequence_decoder.py --recording-path path/to/file
#   python3 sequence_decoder.py --recording-path=path/to/file --convert-escape
#   python3 sequence_decoder.py --recording-path=path/to/file --convert-escape --split-commands
#   python3 sequence_decoder.py --recording-path=path/to/file --show-timing
#   python3 sequence_decoder.py --recording-path=path/to/file --summary          # v2 and v3
#   python3 sequence_decoder.py --recording-path=path/to/file --pane 0           # v2 and v3
#   python3 sequence_decoder.py --recording-path=path/to/file --events-only      # v2 and v3
#   python3 sequence_decoder.py --recording-path=path/to/file --raw-pty=out.bin
#   python3 sequence_decoder.py --recording-path=path/to/file --raw-pty=out.bin --framed

import struct
import sys
import zlib

# ---------------------------------------------------------------------------
# CLI argument parsing
# ---------------------------------------------------------------------------

filename = "sequence.bin"
convert_escape = False
split_commands = False
show_timing = False
summary_only = False
filter_pane = None
events_only = False
raw_pty_out = None
raw_pty_framed = False

args = iter(sys.argv[1:])
for arg in args:
    if arg == "--recording-path" or arg.startswith("--recording-path="):
        # Accept both `--recording-path=FILE` and `--recording-path FILE`,
        # the two forms freminal's own flag takes.
        filename = arg.split("=", 1)[1] if "=" in arg else next(args, "")
        if not filename:
            print("Error: --recording-path requires a value (e.g. --recording-path=FILE)")
            sys.exit(1)
    elif arg == "--raw-pty" or arg.startswith("--raw-pty="):
        # Write concatenated PtyOutput bytes (optionally for one pane via
        # --pane) to the given file path, in event order. Used to replay a
        # recording's raw terminal output into a test harness.
        raw_pty_out = arg.split("=", 1)[1] if "=" in arg else ""
        if not raw_pty_out:
            print("Error: --raw-pty requires a value (e.g. --raw-pty=out.bin)")
            sys.exit(1)
    elif arg == "--framed":
        # Modifier for --raw-pty: preserve the original PTY read boundaries by
        # length-prefixing each event's payload with a u32 LE byte count,
        # instead of concatenating them into one undifferentiated stream.
        #
        # Boundaries matter: a terminal emulator's behaviour can legitimately
        # differ depending on how a byte stream is split across reads (a batch
        # of printable characters that fills a row exactly is a different
        # input than the same characters split in two). Replaying a flat
        # concatenation can therefore both hide real bugs and manufacture
        # artificial ones.
        raw_pty_framed = True
    elif arg == "--convert-escape":
        convert_escape = True
    elif arg == "--split-commands":
        split_commands = True
    elif arg == "--show-timing":
        show_timing = True
    elif arg == "--summary":
        summary_only = True
    elif arg.startswith("--pane"):
        if "=" in arg:
            filter_pane = int(arg.split("=", 1)[1])
        else:
            idx = sys.argv.index(arg)
            if idx + 1 < len(sys.argv):
                filter_pane = int(sys.argv[idx + 1])
            else:
                print("Error: --pane requires a value (e.g. --pane=0 or --pane 0)")
                sys.exit(1)
    elif arg == "--events-only":
        events_only = True

# --framed only means anything as a modifier to --raw-pty. Fail loudly rather
# than silently producing an unframed file the caller will misparse.
if raw_pty_framed and not raw_pty_out:
    print("Error: --framed is a modifier for --raw-pty and requires it")
    sys.exit(1)

# ---------------------------------------------------------------------------
# Read file
# ---------------------------------------------------------------------------

try:
    with open(filename, "rb") as f:
        data = f.read()
except FileNotFoundError:
    print(f"File {filename} not found.")
    sys.exit(1)
except Exception as e:
    print(f"An error occurred: {e}")
    sys.exit(1)

if len(data) < 5:
    print(f"File too short for header (got {len(data)} bytes)")
    sys.exit(1)

magic = data[0:4]
if magic != b"FREC":
    print(f"Invalid magic bytes: {magic!r} (expected b'FREC')")
    sys.exit(1)

version = data[4]

# ---------------------------------------------------------------------------
# Event type names (v2 and v3)
# ---------------------------------------------------------------------------

EVENT_TYPES = {
    0x01: "PtyOutput",
    0x02: "PtyInput",
    0x03: "PaneResize",
    0x04: "WindowResize",
    # 0x05, 0x06, 0x07, 0x09, 0x0A and 0x0B are reserved: no freminal ever
    # wrote them.
    0x08: "PaneClose",
    0x0C: "ThemeChange",
    0x0D: "KeyboardInput",
    0x0E: "MouseMove",
    0x0F: "MouseButton",
    0x10: "MouseScroll",
    0x11: "WindowCreate",
    0x12: "WindowClose",
    0x13: "WindowFocus",
    0x14: "ClipboardPaste",
    0x15: "BellEvent",
    0x16: "SelectionEvent",
    0x17: "WindowMove",
    0x18: "WindowLayout",
    0x19: "TerminalReset",
    0x1A: "ScrollbackClear",
}

# What walking a layout of the wrong shape can raise.
LAYOUT_SHAPE_ERRORS = (AttributeError, KeyError, TypeError, ValueError, RecursionError)


def layout_int(value):
    """Return `value` if it is an integer, else raise ValueError."""
    if type(value) is not int:
        raise ValueError(f"not an integer: {value!r}")
    return value


def format_pane_node(node, focused):
    """Format one node of a pane tree, marking the pane `focused`."""
    ((kind, fields),) = node.items()
    if kind == "Leaf":
        pane_id = layout_int(fields["pane_id"])
        mark = "*" if pane_id == focused else ""
        cols = layout_int(fields["cols"])
        rows = layout_int(fields["rows"])
        return f"pane {pane_id}{mark} {cols}x{rows}"
    if kind != "Split":
        raise ValueError(f"unknown pane node: {kind!r}")
    # Horizontal puts the panes side by side, Vertical one above the other.
    divider = {"Horizontal": "|", "Vertical": "/"}[fields["direction"]]
    first = format_pane_node(fields["first"], focused)
    second = format_pane_node(fields["second"], focused)
    return f"[{fields['ratio']:.3f} {first} {divider} {second}]"


def format_window(window):
    """Format a window snapshot on one line, or return None if it is not one."""
    try:
        width, height = window["size"]
        line = (
            f"window={layout_int(window['window_id'])} "
            f"size={layout_int(width)}x{layout_int(height)}"
        )
        if window["position"] is not None:
            x, y = window["position"]
            line += f" position={layout_int(x)},{layout_int(y)}"
        active_tab = layout_int(window["active_tab"])
        tabs = []
        for tab in window["tabs"]:
            tab_id = layout_int(tab["tab_id"])
            active = " (active)" if tab_id == active_tab else ""
            tree = format_pane_node(tab["pane_tree"]["node"], layout_int(tab["active_pane"]))
            text = f"tab {tab_id}{active}: {tree}"
            if tab["zoomed_pane"] is not None:
                text += f" zoomed={layout_int(tab['zoomed_pane'])}"
            tabs.append(text)
    except LAYOUT_SHAPE_ERRORS:
        return None
    return f"{line} {'; '.join(tabs)}" if tabs else line


def layout_pane_ids(window):
    """The pane IDs in a window snapshot, or None if it is not one."""
    if format_window(window) is None:
        return None
    pane_ids = set()
    nodes = [tab["pane_tree"]["node"] for tab in window["tabs"]]
    while nodes:
        ((kind, fields),) = nodes.pop().items()
        if kind == "Leaf":
            pane_ids.add(fields["pane_id"])
        else:
            nodes.append(fields["first"])
            nodes.append(fields["second"])
    return pane_ids


def decode_payload(payload_raw):
    """Decode an event payload into its field map."""
    try:
        payload_dict = msgpack.unpackb(payload_raw, raw=False)
        # rmp_serde serializes Rust enum variants as {variant_name: {fields...}}.
        # Unwrap the single-key wrapper to get the inner field map.
        if isinstance(payload_dict, dict) and len(payload_dict) == 1:
            inner = next(iter(payload_dict.values()))
            if isinstance(inner, dict):
                payload_dict = inner
    except Exception:
        return {"_raw": payload_raw.hex()}
    if not isinstance(payload_dict, dict):
        return {"_raw": payload_raw.hex()}
    return payload_dict


def format_as_is(fields):
    """Format a map as key=value pairs, each value shown unconverted."""
    return " ".join(f"{k}={v!r}" for k, v in fields.items())


def as_bytes(value):
    """`value` as bytes if it is a byte string or a list of byte values, else None."""
    if isinstance(value, bytes):
        return value
    if isinstance(value, list) and all(type(x) is int and 0 <= x <= 255 for x in value):
        return bytes(value)
    return None


def format_payload(event_type_name, payload_dict, convert_esc=False):
    """Format a decoded msgpack payload for display."""
    if event_type_name in ("PtyOutput", "PtyInput"):
        raw = as_bytes(payload_dict.get("data"))
        if raw is None:
            return format_as_is(payload_dict)
        text = raw.decode("utf-8", errors="replace")
        if convert_esc:
            text = text.replace("\x1b", "ESC")
        return repr(text)

    if event_type_name == "WindowLayout":
        line = format_window(payload_dict.get("window"))
        # Not the byte-string conversion below: a layout's lists of numbers,
        # such as its size, are not bytes.
        return line if line is not None else format_as_is(payload_dict)

    # For other event types, show the payload as key=value pairs.
    parts = []
    for k, v in payload_dict.items():
        raw = as_bytes(v)
        if raw is not None:
            v = raw.decode("utf-8", errors="replace")
        parts.append(f"{k}={v!r}")
    return " ".join(parts)


def pane_id_from_payload(event_type_name, payload_dict):
    """Extract pane_id from a payload dict, if present."""
    return payload_dict.get("pane_id")


# ---------------------------------------------------------------------------
# V1 decoder
# ---------------------------------------------------------------------------

if version == 1:
    if events_only or summary_only or filter_pane is not None:
        # The message names "v2" only; kept byte-identical so v1 output does not
        # change for callers that match on it.
        print("--events-only, --summary, and --pane are only supported for FREC v2 files.")
        sys.exit(1)

    pos = 5
    frame_num = 0

    while pos < len(data):
        if pos + 12 > len(data):
            print(f"Truncated frame header at offset {pos}")
            sys.exit(1)

        timestamp_us = struct.unpack_from("<Q", data, pos)[0]
        data_len = struct.unpack_from("<I", data, pos + 8)[0]
        pos += 12

        if pos + data_len > len(data):
            print(f"Truncated frame data at offset {pos - 12}: need {data_len} bytes, have {len(data) - pos}")
            sys.exit(1)

        frame_data = data[pos:pos + data_len]
        pos += data_len

        decoded_string = frame_data.decode("utf-8", errors="replace")

        if convert_escape:
            decoded_string = decoded_string.replace("\x1b", "ESC")

        timestamp_s = timestamp_us / 1_000_000.0
        prefix = f"[{timestamp_s:8.3f}s] " if show_timing else ""

        if split_commands:
            commands = decoded_string.split("ESC")
            for i, command in enumerate(commands):
                print(f"{prefix}F{frame_num} N{i} ESC " + repr(command))
        else:
            print(f"{prefix}F{frame_num}: " + repr(decoded_string))

        frame_num += 1

    print(f"\nTotal frames: {frame_num}")
    sys.exit(0)

# ---------------------------------------------------------------------------
# V2 / V3 decoder
# ---------------------------------------------------------------------------

if version not in (2, 3):
    print(f"Unsupported version: {version}")
    sys.exit(1)

# Limits mirroring the Rust reader (freminal-terminal-emulator/src/recording.rs).
FLAG_DEFLATE_BLOCKS = 1
# A 64 MiB paste is a MessagePack array of integers, which can encode to about
# twice its size, so a single block may legitimately inflate to 128 MiB plus
# framing. There is no total cap: each block is decoded on its own, which
# already bounds memory.
MAX_BLOCK_RAW_LEN = 144 * 1024 * 1024
BLOCK_HEADER_SIZE = 8
EVENT_HEADER_SIZE = 13


class EventScan:
    """Outcome of iterating the event region, filled in by `iter_events`.

    truncated_at / truncated_what: set when the region ends in an incomplete
        record (v2) or incomplete block (v3); the offset is that record's or
        block's file offset.
    error: set when a v3 block is invalid and the file has a valid footer, or a
        block's records are malformed; iteration stops there. In a footer-less
        v3 file an invalid or cut block is reported as truncation instead.
    blocks / stored_bytes / raw_bytes: v3 totals over the blocks decoded.
    """

    def __init__(self):
        self.truncated_at = None
        self.truncated_what = None
        self.error = None
        self.blocks = 0
        self.stored_bytes = 0
        self.raw_bytes = 0


def iter_events(data, start, end, scan):
    """Yield (offset, timestamp_us, event_type_byte, payload_bytes) for the event region.

    For v2, `offset` is the record's file offset. For v3 it is the file offset
    of the record's block plus the record's offset inside that block's inflated
    data, so it orders events and identifies a block but is not a seekable file
    position. Truncation and block errors are reported through `scan`, not raised.
    """
    if version == 2:
        pos = start
        while pos + EVENT_HEADER_SIZE <= end:
            ts = struct.unpack_from("<Q", data, pos)[0]
            etype = data[pos + 8]
            plen = struct.unpack_from("<I", data, pos + 9)[0]
            if pos + EVENT_HEADER_SIZE + plen > end:
                scan.truncated_at = pos
                scan.truncated_what = "event payload"
                return
            yield (pos, ts, etype, data[pos + EVENT_HEADER_SIZE:pos + EVENT_HEADER_SIZE + plen])
            pos += EVENT_HEADER_SIZE + plen
        return

    def block_fault(cursor, message):
        # Without a footer the writer never finished (a crash), so whatever
        # follows the last good block is a cut or half-written tail -- for
        # example seek-index bytes read as a block header -- and is reported as
        # truncation. With a valid footer the event region is supposed to be
        # whole, so the same fault is a real error.
        if has_footer:
            scan.error = message
        else:
            scan.truncated_at = cursor
            scan.truncated_what = "block"

    cursor = start
    while cursor < end:
        if cursor + BLOCK_HEADER_SIZE > end:
            block_fault(cursor, f"block at offset {cursor}: header runs past the event region")
            return
        stored_len, raw_len = struct.unpack_from("<II", data, cursor)
        if raw_len > MAX_BLOCK_RAW_LEN:
            block_fault(
                cursor,
                f"block at offset {cursor}: raw length {raw_len} exceeds the "
                f"{MAX_BLOCK_RAW_LEN} byte block limit",
            )
            return
        body = cursor + BLOCK_HEADER_SIZE
        if body + stored_len > end:
            block_fault(cursor, f"block at offset {cursor}: data runs past the event region")
            return
        stored = data[body:body + stored_len]

        inflater = zlib.decompressobj()
        try:
            raw = inflater.decompress(stored, raw_len + 1)
        except zlib.error as e:
            block_fault(cursor, f"block at offset {cursor}: bad zlib stream: {e}")
            return
        if len(raw) != raw_len:
            block_fault(
                cursor,
                f"block at offset {cursor}: inflated to {len(raw)} bytes "
                f"(or more), declared {raw_len}",
            )
            return
        if not inflater.eof:
            block_fault(cursor, f"block at offset {cursor}: zlib stream is incomplete")
            return
        if inflater.unused_data or inflater.unconsumed_tail:
            block_fault(cursor, f"block at offset {cursor}: trailing data after the zlib stream")
            return
        scan.blocks += 1
        scan.stored_bytes += stored_len
        scan.raw_bytes += raw_len

        rpos = 0
        while rpos < raw_len:
            if rpos + EVENT_HEADER_SIZE > raw_len:
                scan.error = f"block at offset {cursor}: truncated event header inside block"
                return
            ts = struct.unpack_from("<Q", raw, rpos)[0]
            etype = raw[rpos + 8]
            plen = struct.unpack_from("<I", raw, rpos + 9)[0]
            if rpos + EVENT_HEADER_SIZE + plen > raw_len:
                scan.error = f"block at offset {cursor}: event payload straddles the block end"
                return
            yield (
                cursor + rpos,
                ts,
                etype,
                raw[rpos + EVENT_HEADER_SIZE:rpos + EVENT_HEADER_SIZE + plen],
            )
            rpos += EVENT_HEADER_SIZE + plen
        cursor = body + stored_len

try:
    import msgpack
except ImportError:
    print("The 'msgpack' package is required for FREC v2 and v3 decoding.")
    print("Install it with: pip install msgpack")
    sys.exit(1)

# Header: magic(4) + version(1) + flags(4) + metadata_len(4) = 13
HEADER_FIXED = 13
if len(data) < HEADER_FIXED:
    print(f"File too short for v{version} header (got {len(data)} bytes)")
    sys.exit(1)

flags = struct.unpack_from("<I", data, 5)[0]
if version == 3 and flags != FLAG_DEFLATE_BLOCKS:
    print(f"Error: unsupported flags 0x{flags:08X}")
    sys.exit(1)
metadata_len = struct.unpack_from("<I", data, 9)[0]

if len(data) < HEADER_FIXED + metadata_len:
    print(f"File too short for metadata blob (need {HEADER_FIXED + metadata_len}, got {len(data)})")
    sys.exit(1)

metadata_blob = data[HEADER_FIXED:HEADER_FIXED + metadata_len]
try:
    metadata = msgpack.unpackb(metadata_blob, raw=False)
except (msgpack.exceptions.UnpackException, ValueError, TypeError) as e:
    print(f"Error: the header metadata is not valid MessagePack: {e}", file=sys.stderr)
    sys.exit(1)
if not isinstance(metadata, dict):
    print("Error: the header metadata is not a map with named fields", file=sys.stderr)
    sys.exit(1)

# Footer: last 28 bytes (v2) or 36 bytes (v3)
FOOTER_SIZE = 28 if version == 2 else 36
footer_start = len(data) - FOOTER_SIZE
has_footer = True
if footer_start < HEADER_FIXED + metadata_len:
    print("File too short for footer — treating as truncated recording.")
    has_footer = False
    footer_start = len(data)  # No footer; events extend to EOF

footer_magic = data[-4:] if has_footer else b""
if has_footer and footer_magic != b"FREC":
    print(f"Invalid footer magic: {footer_magic!r} — treating as truncated recording.")
    has_footer = False
    footer_start = len(data)  # Decode events to EOF

if has_footer:
    seek_index_offset = struct.unpack_from("<Q", data, footer_start)[0]
    total_duration_us = struct.unpack_from("<Q", data, footer_start + 8)[0]
    total_events = struct.unpack_from("<Q", data, footer_start + 16)[0]
    dropped_events = struct.unpack_from("<Q", data, footer_start + 24)[0] if version == 3 else 0
else:
    seek_index_offset = 0
    total_duration_us = 0
    total_events = 0
    dropped_events = 0

if version == 3 and has_footer:
    # Mirror the Rust reader: the seek index must lie between the metadata and the footer.
    if seek_index_offset > footer_start:
        print("Error: seek index overlaps footer")
        sys.exit(1)
    if seek_index_offset < HEADER_FIXED + metadata_len:
        print("Error: seek index precedes the event region")
        sys.exit(1)

# Event region bounds, shared by every mode.
region_start = HEADER_FIXED + metadata_len
region_end = footer_start
if seek_index_offset > 0 and seek_index_offset < len(data):
    region_end = min(region_end, seek_index_offset)

# ---------------------------------------------------------------------------
# Summary mode
# ---------------------------------------------------------------------------

if summary_only:
    # Count first: a v3 summary reports block totals that are only known after decoding.
    type_counts = {}
    last_layouts = {}  # window_id -> the window of its last WindowLayout event
    closed_windows = set()  # windows closed since their last layout
    unreadable_layouts = 0  # WindowLayout events that do not name their window
    scan = EventScan()
    for _off, _ts, etype, payload_raw in iter_events(data, region_start, region_end, scan):
        name = EVENT_TYPES.get(etype, f"Unknown(0x{etype:02X})")
        type_counts[name] = type_counts.get(name, 0) + 1
        if name == "WindowLayout":
            window = decode_payload(payload_raw).get("window")
            wid = window.get("window_id") if isinstance(window, dict) else None
            if type(wid) is int:
                last_layouts[wid] = window
                closed_windows.discard(wid)
            else:
                unreadable_layouts += 1
        elif name == "WindowClose":
            wid = decode_payload(payload_raw).get("window_id")
            if type(wid) is int:
                closed_windows.add(wid)

    def describe_window(window):
        line = format_window(window)
        if line is not None:
            return line
        return format_as_is(window)

    print(f"=== FREC v{version} Recording Summary ===")
    print(f"File:            {filename}")
    print(f"Version:         {version}")
    print(f"Flags:           0x{flags:08X}")
    print(f"Duration:        {total_duration_us / 1_000_000:.3f}s")
    print(f"Total events:    {total_events}")
    if version == 3:
        print(f"Dropped events:  {dropped_events}")
        print(f"Blocks:          {scan.blocks}")
        print(f"Stored bytes:    {scan.stored_bytes}")
        print(f"Raw bytes:       {scan.raw_bytes}")
    print()
    print("--- Metadata ---")
    print(f"  Freminal:      {metadata.get('freminal_version', '?')}")
    print(f"  Created at:    {metadata.get('created_at', '?')}")
    print(f"  $TERM:         {metadata.get('term', '?')}")
    print(f"  Scrollback:    {metadata.get('scrollback_limit', '?')}")

    # A missing topology or window list means there are no windows.
    topo = metadata.get("initial_topology", {})
    windows = topo.get("windows", []) if isinstance(topo, dict) else topo
    if isinstance(windows, list) and all(isinstance(w, dict) for w in windows):
        print(f"  Windows:       {len(windows)}")
        for w in windows:
            print(f"    {describe_window(w)}")
    else:
        print(f"  Windows:       unreadable: {windows!r}")
    print()

    if last_layouts or unreadable_layouts:
        print("--- Last Layouts ---")
        for wid, window in last_layouts.items():
            closed = " (closed)" if wid in closed_windows else ""
            print(f"  {describe_window(window)}{closed}")
        if unreadable_layouts:
            print(f"  Unreadable: {unreadable_layouts} (a window's last layout may be missing)")
        print()

    if scan.truncated_at is not None:
        kind = scan.truncated_what.split()[0]
        print(f"  Warning: truncated {kind} at offset {scan.truncated_at}, stopping count.")

    print("--- Event Counts ---")
    for name in sorted(type_counts.keys()):
        print(f"  {name:20s}: {type_counts[name]}")

    if scan.error is not None:
        print(f"Error: {scan.error}", file=sys.stderr)
        sys.exit(1)
    sys.exit(0)

# ---------------------------------------------------------------------------
# Event stream decoding
# ---------------------------------------------------------------------------

scan = EventScan()
events = iter_events(data, region_start, region_end, scan)

event_num = 0

# ---------------------------------------------------------------------------
# Raw PTY-output export mode (v2 and v3): concatenate PtyOutput payload bytes in
# event order (optionally filtered to one pane) and write them to a file.
# ---------------------------------------------------------------------------

if raw_pty_out is not None:
    collected = bytearray()
    event_count = 0
    decode_failures = []  # byte offsets of events whose payload failed to decode
    unwritable = 0  # PtyOutput events whose data is not bytes
    for number, (event_offset, _ts, etype, payload_raw) in enumerate(events):
        if EVENT_TYPES.get(etype) != "PtyOutput":
            continue
        try:
            pd = msgpack.unpackb(payload_raw, raw=False)
        except Exception:
            decode_failures.append(event_offset)
            continue
        if isinstance(pd, dict) and len(pd) == 1:
            inner = next(iter(pd.values()))
            if isinstance(inner, dict):
                pd = inner
        if not isinstance(pd, dict):
            decode_failures.append(event_offset)
            continue
        # Strict pane filter: a PtyOutput event with no pane_id (or a
        # non-matching one) is excluded when --pane is given, rather than
        # matching every pane.
        if filter_pane is not None and pd.get("pane_id") != filter_pane:
            continue
        raw = as_bytes(pd.get("data"))
        if raw is None:
            print(
                f"Warning: E{number} PtyOutput has no bytes in its data; skipped.",
                file=sys.stderr,
            )
            unwritable += 1
            continue
        if raw_pty_framed:
            collected.extend(struct.pack("<I", len(raw)))
            event_count += 1
        collected.extend(raw)

    with open(raw_pty_out, "wb") as out:
        out.write(collected)
    if raw_pty_framed:
        print(
            f"Wrote {len(collected)} bytes ({event_count} length-framed PtyOutput "
            f"events) to {raw_pty_out}"
        )
    else:
        print(f"Wrote {len(collected)} bytes of PtyOutput to {raw_pty_out}")

    # A partial export (truncated stream or undecodable payloads) must fail
    # loudly so callers never silently replay incomplete data.
    # The final record's payload (or block) runs past the event region: the
    # recording is truncated and we cannot trust the tail.
    # A v3 file without a valid footer was never finished, even when it ends
    # exactly on a block boundary, so it counts as truncated too.
    unfinished = version == 3 and not has_footer
    truncated = scan.truncated_at is not None or unfinished
    if unfinished:
        where = (
            f" (last complete block ends at offset {scan.truncated_at})"
            if scan.truncated_at is not None
            else ""
        )
        print(
            "Error: recording has no valid footer, so it was not finished and may be "
            f"missing its end{where}; export is incomplete.",
            file=sys.stderr,
        )
    elif truncated:
        print("Error: recording is truncated; export is incomplete.", file=sys.stderr)
    if scan.error is not None:
        print(f"Error: {scan.error}; export is incomplete.", file=sys.stderr)
    if decode_failures:
        print(
            f"Error: {len(decode_failures)} event payload(s) failed to decode "
            f"(byte offsets: {decode_failures}); export is incomplete.",
            file=sys.stderr,
        )
    incomplete = truncated or decode_failures or unwritable or scan.error is not None
    sys.exit(1 if incomplete else 0)

# Print header info
if not events_only:
    print(f"=== FREC v{version} | {metadata.get('freminal_version', '?')} | "
          f"duration {total_duration_us / 1_000_000:.3f}s | "
          f"{total_events} events ===")
    print()

for _offset, timestamp_us, event_type_byte, payload_raw in events:
    event_type_name = EVENT_TYPES.get(event_type_byte, f"Unknown(0x{event_type_byte:02X})")

    payload_dict = decode_payload(payload_raw)

    # Apply filters
    if filter_pane is not None:
        pid = pane_id_from_payload(event_type_name, payload_dict)
        other_pane = pid is not None and pid != filter_pane
        if event_type_name == "WindowLayout":
            # A layout names many panes. One that cannot be read is shown.
            pane_ids = layout_pane_ids(payload_dict.get("window"))
            other_pane = pane_ids is not None and filter_pane not in pane_ids
        if other_pane:
            event_num += 1
            continue

    if events_only:
        # Only show topology/lifecycle events, not PTY data or mouse moves
        if event_type_name in ("PtyOutput", "PtyInput", "MouseMove"):
            event_num += 1
            continue

    # Format output
    timestamp_s = timestamp_us / 1_000_000.0
    prefix = f"[{timestamp_s:8.3f}s] " if show_timing else ""

    payload_str = format_payload(event_type_name, payload_dict, convert_escape)

    if split_commands and event_type_name in ("PtyOutput", "PtyInput"):
        raw = payload_dict.get("data", b"")
        if isinstance(raw, bytes):
            text = raw.decode("utf-8", errors="replace")
        else:
            text = str(raw)
        if convert_escape:
            text = text.replace("\x1b", "ESC")
        commands = text.split("ESC")
        for i, command in enumerate(commands):
            print(f"{prefix}E{event_num} {event_type_name} N{i} ESC " + repr(command))
    else:
        print(f"{prefix}E{event_num} {event_type_name}: {payload_str}")

    event_num += 1

if scan.truncated_at is not None:
    print(f"Truncated {scan.truncated_what} at offset {scan.truncated_at}")

print(f"\nTotal events decoded: {event_num}")

if scan.error is not None:
    print(f"Error: {scan.error}", file=sys.stderr)
    sys.exit(1)
