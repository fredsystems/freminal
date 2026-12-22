#!/usr/bin/env python3

# A helper script to evaluate terminal session recordings.
#
# Supports FREC v1 (legacy) and FREC v2 (current) formats.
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
#   Each block inflates to exactly raw_len bytes (at most 80 MiB) of whole v2 event
#   records. A record never straddles a block boundary.
#   Seek index: as v2.
#   Footer: [u64 LE seek_index_offset] [u64 LE total_duration_us] [u64 LE total_events]
#           [u64 LE dropped_events] [4B magic]   (36 bytes; v2's footer is 28 bytes)
#   A file with no valid footer (a crash) is decoded block by block up to the first
#   incomplete block.
#
# Usage:
#   python3 sequence_decoder.py --recording-path=path/to/file
#   python3 sequence_decoder.py --recording-path path/to/file
#   python3 sequence_decoder.py --recording-path=path/to/file --convert-escape
#   python3 sequence_decoder.py --recording-path=path/to/file --convert-escape --split-commands
#   python3 sequence_decoder.py --recording-path=path/to/file --show-timing
#   python3 sequence_decoder.py --recording-path=path/to/file --summary          # v2 only
#   python3 sequence_decoder.py --recording-path=path/to/file --pane 0           # v2 only
#   python3 sequence_decoder.py --recording-path=path/to/file --events-only      # v2 only
#   python3 sequence_decoder.py --recording-path=path/to/file --raw-pty=out.bin
#   python3 sequence_decoder.py --recording-path=path/to/file --raw-pty=out.bin --framed

import struct
import sys
import json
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
# Event type names (v2)
# ---------------------------------------------------------------------------

EVENT_TYPES = {
    0x01: "PtyOutput",
    0x02: "PtyInput",
    0x03: "PaneResize",
    0x04: "WindowResize",
    0x05: "TabCreate",
    0x06: "TabClose",
    0x07: "PaneSplit",
    0x08: "PaneClose",
    0x09: "FocusChange",
    0x0A: "ZoomToggle",
    0x0B: "TabSwitch",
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
}


def format_payload(event_type_name, payload_dict, convert_esc=False):
    """Format a decoded msgpack payload for display."""
    if event_type_name in ("PtyOutput", "PtyInput"):
        raw = payload_dict.get("data", b"")
        if isinstance(raw, list):
            raw = bytes(raw)
        if isinstance(raw, bytes):
            text = raw.decode("utf-8", errors="replace")
        else:
            text = str(raw)
        if convert_esc:
            text = text.replace("\x1b", "ESC")
        return repr(text)

    # For other event types, show the payload as key=value pairs.
    parts = []
    for k, v in payload_dict.items():
        if isinstance(v, list) and all(isinstance(x, int) for x in v):
            v = bytes(v).decode("utf-8", errors="replace")
        elif isinstance(v, bytes):
            v = v.decode("utf-8", errors="replace")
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
MAX_BLOCK_RAW_LEN = 80 * 1024 * 1024
MAX_TOTAL_RAW_LEN = 1024 * 1024 * 1024
BLOCK_HEADER_SIZE = 8
EVENT_HEADER_SIZE = 13


class EventScan:
    """Outcome of iterating the event region, filled in by `iter_events`.

    truncated_at / truncated_what: set when the region ends in an incomplete
        record (v2) or incomplete block (v3); the offset is that record's or
        block's file offset.
    error: set when a complete v3 block is invalid; iteration stops there.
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

    cursor = start
    total_raw = 0
    while cursor < end:
        if cursor + BLOCK_HEADER_SIZE > end:
            scan.truncated_at = cursor
            scan.truncated_what = "block"
            return
        stored_len, raw_len = struct.unpack_from("<II", data, cursor)
        if raw_len > MAX_BLOCK_RAW_LEN:
            scan.error = (
                f"block at offset {cursor}: raw length {raw_len} exceeds the "
                f"{MAX_BLOCK_RAW_LEN} byte block limit"
            )
            return
        total_raw += raw_len
        if total_raw > MAX_TOTAL_RAW_LEN:
            scan.error = (
                f"block at offset {cursor}: decompressed total exceeds the "
                f"{MAX_TOTAL_RAW_LEN} byte budget"
            )
            return
        body = cursor + BLOCK_HEADER_SIZE
        if body + stored_len > end:
            scan.truncated_at = cursor
            scan.truncated_what = "block"
            return
        stored = data[body:body + stored_len]

        inflater = zlib.decompressobj()
        try:
            raw = inflater.decompress(stored, raw_len + 1)
        except zlib.error as e:
            scan.error = f"block at offset {cursor}: bad zlib stream: {e}"
            return
        if len(raw) != raw_len:
            scan.error = (
                f"block at offset {cursor}: inflated to {len(raw)} bytes "
                f"(or more), declared {raw_len}"
            )
            return
        if not inflater.eof:
            scan.error = f"block at offset {cursor}: zlib stream is incomplete"
            return
        if inflater.unused_data or inflater.unconsumed_tail:
            scan.error = f"block at offset {cursor}: trailing data after the zlib stream"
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
    print("The 'msgpack' package is required for FREC v2 decoding.")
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
metadata = msgpack.unpackb(metadata_blob, raw=False)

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
    scan = EventScan()
    for _off, _ts, etype, _payload in iter_events(data, region_start, region_end, scan):
        name = EVENT_TYPES.get(etype, f"Unknown(0x{etype:02X})")
        type_counts[name] = type_counts.get(name, 0) + 1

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

    topo = metadata.get("initial_topology", {})
    windows = topo.get("windows", [])
    print(f"  Windows:       {len(windows)}")
    for w in windows:
        wid = w.get("window_id", "?")
        size = w.get("size", ("?", "?"))
        tabs = w.get("tabs", [])
        print(f"    Window {wid}: {size[0]}x{size[1]}, {len(tabs)} tab(s)")
        for t in tabs:
            tid = t.get("tab_id", "?")
            panes = t.get("pane_tree", {})
            print(f"      Tab {tid}: pane tree = {json.dumps(panes, default=str)[:100]}")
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
# Raw PTY-output export mode (v2): concatenate PtyOutput payload bytes in
# event order (optionally filtered to one pane) and write them to a file.
# ---------------------------------------------------------------------------

if raw_pty_out is not None:
    collected = bytearray()
    event_count = 0
    decode_failures = []  # byte offsets of events whose payload failed to decode
    for event_offset, _ts, etype, payload_raw in events:
        if EVENT_TYPES.get(etype) != "PtyOutput":
            continue
        try:
            pd = msgpack.unpackb(payload_raw, raw=False)
        except (msgpack.exceptions.UnpackException, ValueError):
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
        raw = pd.get("data", b"")
        if isinstance(raw, list):
            raw = bytes(raw)
        if isinstance(raw, bytes):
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
    truncated = scan.truncated_at is not None
    if truncated:
        print("Error: recording is truncated; export is incomplete.", file=sys.stderr)
    if scan.error is not None:
        print(f"Error: {scan.error}; export is incomplete.", file=sys.stderr)
    if decode_failures:
        print(
            f"Error: {len(decode_failures)} event payload(s) failed to decode "
            f"(byte offsets: {decode_failures}); export is incomplete.",
            file=sys.stderr,
        )
    sys.exit(1 if (truncated or decode_failures or scan.error is not None) else 0)

# Print header info
if not events_only:
    print(f"=== FREC v{version} | {metadata.get('freminal_version', '?')} | "
          f"duration {total_duration_us / 1_000_000:.3f}s | "
          f"{total_events} events ===")
    print()

for _offset, timestamp_us, event_type_byte, payload_raw in events:
    event_type_name = EVENT_TYPES.get(event_type_byte, f"Unknown(0x{event_type_byte:02X})")

    # Decode msgpack payload
    try:
        payload_dict = msgpack.unpackb(payload_raw, raw=False)
        # rmp_serde serializes Rust enum variants as {variant_name: {fields...}}.
        # Unwrap the single-key wrapper to get the inner field map.
        if isinstance(payload_dict, dict) and len(payload_dict) == 1:
            inner = next(iter(payload_dict.values()))
            if isinstance(inner, dict):
                payload_dict = inner
    except Exception:
        payload_dict = {"_raw": payload_raw.hex()}

    # Apply filters
    if filter_pane is not None:
        pid = pane_id_from_payload(event_type_name, payload_dict)
        if pid is not None and pid != filter_pane:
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
