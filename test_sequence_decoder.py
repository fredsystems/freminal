#!/usr/bin/env python3

# Tests for sequence_decoder.py, run as a subprocess on real files.
#
#   cargo xtask test-decoder
#
# msgpack is imported unconditionally: without it these tests must fail, not be
# skipped. Expected output is written out as literals, never computed by the
# decoder's own code.

import random
import re
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import msgpack

ROOT = Path(__file__).resolve().parent
DECODER = ROOT / "sequence_decoder.py"
FIXTURES = ROOT / "freminal-terminal-emulator" / "tests" / "fixtures" / "frec"
LAYOUT_FIXTURE = FIXTURES / "v3_layout_events.frec"
V2_FIXTURE = FIXTURES / "v2_written_by_v2_writer.frec"
SEEDS = ROOT / "fuzz" / "seeds" / "frec_parse"
RECORDING_RS = ROOT / "freminal-terminal-emulator" / "src" / "recording.rs"

FIRST_LAYOUT = (
    "window=0 size=1200x800 position=10,20 tab 0 (active): "
    "[0.500 pane 0 60x40 | pane 5* 60x40]"
)
LAST_LAYOUT = (
    "window=0 size=1200x800 tab 0 (active): "
    "[0.500 pane 0 60x40 | [0.250 pane 5* 60x10 / pane 6 60x30]]; "
    "tab 1: pane 7* 120x40 zoomed=7"
)

E0 = r"E0 PtyOutput: '\x1b[1mzero\r\n'"
E1 = "E1 PtyOutput: 'early'"
E2 = f"E2 WindowLayout: {FIRST_LAYOUT}"
E3 = "E3 TerminalReset: pane_id=0"
E4 = "E4 ScrollbackClear: pane_id=5"
E5 = f"E5 WindowLayout: {LAST_LAYOUT}"
E6 = "E6 PaneClose: pane_id=6"
E7 = "E7 WindowClose: window_id=0"


def event(event_type, payload, timestamp_us=1000):
    """One event record. `payload` is packed unless it is already bytes."""
    if not isinstance(payload, bytes):
        payload = msgpack.packb(payload)
    return struct.pack("<QBI", timestamp_us, event_type, len(payload)) + payload


def header(version, flags, metadata):
    if not isinstance(metadata, bytes):
        metadata = msgpack.packb(metadata)
    return b"FREC" + struct.pack("<BII", version, flags, len(metadata)) + metadata


def v2_file(events, metadata=None):
    start = header(2, 0, {} if metadata is None else metadata) + b"".join(events)
    seek_index = struct.pack("<Q", 0)
    footer = struct.pack("<QQQ", len(start), 0, len(events)) + b"FREC"
    return start + seek_index + footer


def block(records):
    stored = zlib.compress(records)
    return struct.pack("<II", len(stored), len(records)) + stored


def v3_file(blocks, footer=True):
    data = header(3, 1, {}) + b"".join(blocks)
    if footer:
        seek_offset = len(data)
        data += struct.pack("<Q", 0)
        data += struct.pack("<QQQQ", seek_offset, 0, len(blocks), 0) + b"FREC"
    return data


def layout(window):
    return event(0x18, {"WindowLayout": {"window": window}})


def nested_window(depth):
    """The MessagePack of a window whose one tab nests `depth` splits.

    Spliced together, because msgpack will not pack a tree this deep.
    """
    window = one_pane_window(0, 0)
    leaf = msgpack.packb(window["tabs"][0]["pane_tree"]["node"])
    fields = {"direction": "Horizontal", "ratio": 0.5}
    split = b"\x81" + msgpack.packb("Split") + b"\x84" + msgpack.packb(fields)[1:]
    split += msgpack.packb("second") + leaf + msgpack.packb("first")
    packed = msgpack.packb(window)
    assert packed.count(leaf) == 1
    return packed.replace(leaf, split * depth + leaf)


def one_pane_window(window_id, pane_id, **changes):
    leaf = {"pane_id": pane_id, "cols": 80, "rows": 24}
    tab = {
        "tab_id": 0,
        "pane_tree": {"node": {"Leaf": leaf}},
        "active_pane": pane_id,
        "zoomed_pane": None,
    }
    window = {
        "window_id": window_id,
        "position": None,
        "size": [640, 480],
        "tabs": [tab],
        "active_tab": 0,
    }
    window.update(changes)
    return window


class DecoderTestCase(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def write(self, data):
        path = self.tmp / "input.frec"
        path.write_bytes(data)
        return path

    def run_decoder(self, path, *args):
        return subprocess.run(
            [sys.executable, str(DECODER), f"--recording-path={path}", *args],
            capture_output=True,
            text=True,
            encoding="utf-8",
            cwd=self.tmp,
            check=False,
        )

    def decode(self, path, *args):
        """Run a decode that must succeed, and return its standard output."""
        result = self.run_decoder(path, *args)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stderr, "")
        return result.stdout

    def event_lines(self, path, *args):
        """The lines of an event-stream decode that describe events."""
        return [line for line in self.decode(path, *args).splitlines() if re.match(r"E\d+ ", line)]

    def raw_pty(self, path, *args):
        out = self.tmp / "pty.out"
        self.decode(path, f"--raw-pty={out}", *args)
        return out.read_bytes()


class LayoutRecording(DecoderTestCase):
    def test_every_event_is_printed_on_its_own_line(self):
        self.assertEqual(
            self.decode(LAYOUT_FIXTURE),
            "=== FREC v3 | 0.13.0 | duration 0.008s | 8 events ===\n\n"
            + "".join(f"{line}\n" for line in (E0, E1, E2, E3, E4, E5, E6, E7))
            + "\nTotal events decoded: 8\n",
        )

    def test_pane_filter_shows_the_layouts_that_hold_the_pane(self):
        # Events that name no pane are always shown.
        cases = {
            "0": [E0, E2, E3, E5, E7],
            "5": [E1, E2, E4, E5, E7],
            "7": [E5, E7],
            "9": [E7],
        }
        for pane, expected in cases.items():
            with self.subTest(pane=pane):
                self.assertEqual(self.event_lines(LAYOUT_FIXTURE, "--pane", pane), expected)

    def test_events_only_leaves_out_pty_data(self):
        self.assertEqual(
            self.event_lines(LAYOUT_FIXTURE, "--events-only"), [E2, E3, E4, E5, E6, E7]
        )

    def test_summary_shows_header_windows_and_the_last_layouts(self):
        out = self.decode(LAYOUT_FIXTURE, "--summary")
        self.assertIn(
            "  Windows:       1\n"
            "    window=0 size=1200x800 position=10,20 tab 0 (active): pane 0* 120x40\n"
            "\n"
            "--- Last Layouts ---\n"
            f"  {LAST_LAYOUT} (closed)\n"
            "\n"
            "--- Event Counts ---\n",
            out,
        )
        self.assertNotIn(FIRST_LAYOUT, out)
        self.assertIn("  WindowLayout        : 2\n", out)


class PaneNoLayoutHasNamed(DecoderTestCase):
    """Output, resize, reset and close of a pane can precede the layout naming it."""

    def setUp(self):
        super().setUp()
        self.path = self.write(
            v2_file(
                [
                    event(0x01, {"PtyOutput": {"pane_id": 3, "data": list(b"new")}}),
                    event(0x03, {"PaneResize": {"pane_id": 3, "cols": 80, "rows": 24}}),
                    event(0x19, {"TerminalReset": {"pane_id": 3}}),
                    event(0x08, {"PaneClose": {"pane_id": 3}}),
                ]
            )
        )
        self.lines = [
            "E0 PtyOutput: 'new'",
            "E1 PaneResize: pane_id=3 cols=80 rows=24",
            "E2 TerminalReset: pane_id=3",
            "E3 PaneClose: pane_id=3",
        ]

    def test_events_decode_with_and_without_a_pane_filter(self):
        self.assertEqual(self.event_lines(self.path), self.lines)
        self.assertEqual(self.event_lines(self.path, "--pane=3"), self.lines)
        self.assertEqual(self.event_lines(self.path, "--events-only"), self.lines[1:])

    def test_summary_has_no_layout_heading(self):
        out = self.decode(self.path, "--summary")
        self.assertIn("  PtyOutput           : 1\n", out)
        self.assertNotIn("Last Layouts", out)

    def test_raw_pty_exports_the_output(self):
        self.assertEqual(self.raw_pty(self.path), b"new")
        self.assertEqual(self.raw_pty(self.path, "--pane=3"), b"new")
        self.assertEqual(self.raw_pty(self.path, "--framed"), b"\x03\x00\x00\x00new")

    def test_raw_pty_of_a_pane_named_later(self):
        self.assertEqual(self.raw_pty(LAYOUT_FIXTURE, "--pane=5"), b"early")


class Layouts(DecoderTestCase):
    def test_summary_keeps_one_layout_per_window_and_marks_only_the_closed(self):
        path = self.write(
            v2_file(
                [
                    layout(one_pane_window(0, 1)),
                    layout(one_pane_window(1, 2)),
                    event(0x12, {"WindowClose": {"window_id": 0}}),
                    layout(one_pane_window(1, 4, position=[-5, 7])),
                ]
            )
        )
        self.assertIn(
            "--- Last Layouts ---\n"
            "  window=0 size=640x480 tab 0 (active): pane 1* 80x24 (closed)\n"
            "  window=1 size=640x480 position=-5,7 tab 0 (active): pane 4* 80x24\n"
            "\n",
            self.decode(path, "--summary"),
        )

    def test_malformed_layout_is_printed_as_key_value_pairs(self):
        cases = {
            "no tabs": ({"window_id": 0}, "window={'window_id': 0}"),
            "not a map": (5, "window=5"),
            "a list of large numbers": ([640, 480], "window=[640, 480]"),
        }
        for name, (window, printed) in cases.items():
            with self.subTest(name):
                path = self.write(v2_file([layout(window)]))
                expected = [f"E0 WindowLayout: {printed}"]
                self.assertEqual(self.event_lines(path), expected)
                # Which panes it holds is unknown, so a pane filter keeps it.
                self.assertEqual(self.event_lines(path, "--pane=1"), expected)
                self.decode(path, "--summary")

    def test_wrongly_typed_fields_fall_back(self):
        cases = [
            one_pane_window(0, 1, size="ab"),
            one_pane_window(0, 1, position=[1]),
            one_pane_window(0, 1, tabs=[{"tab_id": 0}]),
            one_pane_window(0, True),
        ]
        for window in cases:
            with self.subTest(window=window):
                path = self.write(v2_file([layout(window)]))
                (line,) = self.event_lines(path)
                self.assertTrue(line.startswith("E0 WindowLayout: window={"), line)

    def test_payload_that_is_not_a_map_is_shown_as_hex(self):
        path = self.write(v2_file([event(0x18, msgpack.packb(5))]))
        self.assertEqual(self.event_lines(path, "--pane=1"), ["E0 WindowLayout: _raw='05'"])
        self.assertIn("WindowLayout", self.decode(path, "--summary"))


class NestedTooDeep(DecoderTestCase):
    DEEP = 200_000

    def test_layout_is_shown_as_hex_and_the_events_after_it_decode(self):
        wrapper = b"\x81" + msgpack.packb("WindowLayout") + b"\x81" + msgpack.packb("window")
        after = event(0x08, {"PaneClose": {"pane_id": 3}})
        for depth, shown in ((3, "window=0 size=640x480 tab 0"), (self.DEEP, "_raw='81")):
            with self.subTest(depth=depth):
                deep = event(0x18, wrapper + nested_window(depth))
                path = self.write(v2_file([layout(one_pane_window(0, 1)), deep, after]))
                lines = self.event_lines(path)
                self.assertTrue(lines[1].startswith(f"E1 WindowLayout: {shown}"), lines[1][:80])
                self.assertEqual(lines[2], "E2 PaneClose: pane_id=3")

    def test_summary_says_that_a_layout_could_not_be_read(self):
        wrapper = b"\x81" + msgpack.packb("WindowLayout") + b"\x81" + msgpack.packb("window")
        deep = event(0x18, wrapper + nested_window(self.DEEP))
        path = self.write(v2_file([layout(one_pane_window(0, 1)), deep]))
        self.assertIn(
            "--- Last Layouts ---\n"
            "  window=0 size=640x480 tab 0 (active): pane 1* 80x24\n"
            "  Unreadable: 1 (a window's last layout may be missing)\n",
            self.decode(path, "--summary"),
        )
        self.assertIn(
            "--- Last Layouts ---\n"
            "  Unreadable: 1 (a window's last layout may be missing)\n",
            self.decode(self.write(v2_file([deep])), "--summary"),
        )

    def test_header_is_refused(self):
        for depth, code in ((3, 0), (self.DEEP, 1)):
            with self.subTest(depth=depth):
                metadata = b"\x81" + msgpack.packb("initial_topology") + b"\x81"
                metadata += msgpack.packb("windows") + b"\x91" + nested_window(depth)
                result = self.run_decoder(self.write(v2_file([], metadata)), "--summary")
                self.assertEqual(result.returncode, code, result.stderr)
                if code:
                    self.assertIn("Error: the header metadata is not valid", result.stderr)
                    self.assertNotIn("Traceback", result.stderr)


class EventTypes(DecoderTestCase):
    def test_reserved_and_unknown_types_are_shown_as_unknown(self):
        numbers = [0x05, 0x06, 0x07, 0x09, 0x0A, 0x0B, 0x1B, 0xFF]
        path = self.write(v2_file([event(n, {}) for n in numbers]))
        names = [line.split()[1] for line in self.event_lines(path)]
        self.assertEqual(
            names,
            [
                "Unknown(0x05):",
                "Unknown(0x06):",
                "Unknown(0x07):",
                "Unknown(0x09):",
                "Unknown(0x0A):",
                "Unknown(0x0B):",
                "Unknown(0x1B):",
                "Unknown(0xFF):",
            ],
        )

    def test_names_agree_with_the_rust_event_type_enum(self):
        source = RECORDING_RS.read_text(encoding="utf-8")
        body = source.split("pub enum EventType {", 1)[1].split("\n}", 1)[0]
        rust = {
            int(number, 16): name
            for name, number in re.findall(r"^\s+(\w+) = (0x[0-9A-F]{2}),$", body, re.MULTILINE)
        }
        self.assertIn(0x01, rust)

        path = self.write(v2_file([event(n, {}) for n in range(256)]))
        named = {}
        for number, line in enumerate(self.event_lines(path)):
            name = line.split()[1].rstrip(":")
            if not name.startswith("Unknown("):
                named[number] = name
        self.assertEqual(named, rust)


def pty_output(**fields):
    return event(0x01, {"PtyOutput": {"pane_id": 0, **fields}})


class ByteFieldsThatHoldNoBytes(DecoderTestCase):
    def setUp(self):
        super().setUp()
        key = {"window_id": 0, "pane_id": 0, "key_name": "a", "modifiers": 0}
        self.path = self.write(
            v2_file(
                [
                    pty_output(data=[300]),
                    pty_output(),
                    pty_output(data={"a": 1}),
                    pty_output(data="abc"),
                    pty_output(data=5),
                    pty_output(data=[111, -1]),
                    pty_output(data=["a"]),
                    pty_output(data=list(b"ok")),
                    event(0x02, {"PtyInput": {"pane_id": 0, "data": [300]}}),
                    event(0x14, {"ClipboardPaste": {"pane_id": 0, "data": [256]}}),
                    event(0x0D, {"KeyboardInput": {**key, "encoded": [999]}}),
                ]
            )
        )

    def test_value_is_printed_as_it_is(self):
        expected = [
            "E0 PtyOutput: pane_id=0 data=[300]",
            "E1 PtyOutput: pane_id=0",
            "E2 PtyOutput: pane_id=0 data={'a': 1}",
            "E3 PtyOutput: pane_id=0 data='abc'",
            "E4 PtyOutput: pane_id=0 data=5",
            "E5 PtyOutput: pane_id=0 data=[111, -1]",
            "E6 PtyOutput: pane_id=0 data=['a']",
            "E7 PtyOutput: 'ok'",
            "E8 PtyInput: pane_id=0 data=[300]",
            "E9 ClipboardPaste: pane_id=0 data=[256]",
            "E10 KeyboardInput: window_id=0 pane_id=0 key_name='a' modifiers=0 encoded=[999]",
        ]
        self.assertEqual(self.event_lines(self.path), expected)
        self.assertEqual(self.event_lines(self.path, "--pane=0"), expected)
        self.assertEqual(self.event_lines(self.path, "--pane=1"), [])

    def test_raw_pty_skips_them_warns_and_fails(self):
        warnings = "".join(
            f"Warning: E{n} PtyOutput has no bytes in its data; skipped.\n" for n in range(7)
        )
        cases = [([], b"ok"), (["--framed"], b"\x02\x00\x00\x00ok"), (["--pane=0"], b"ok")]
        for args, written in cases:
            with self.subTest(args=args):
                out = self.tmp / "pty.out"
                result = self.run_decoder(self.path, f"--raw-pty={out}", *args)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stderr, warnings)
                self.assertEqual(out.read_bytes(), written)

    def test_raw_pty_of_another_pane_is_complete(self):
        self.assertEqual(self.raw_pty(self.path, "--pane=1"), b"")


JUNK = [None, True, -1, 0, 255, 256, 2**40, 1.5, "x", b"y", [], [300], [-1], ["z"], {}, {"a": 1}]


def fixture_events():
    """The (type byte, payload) pairs of the committed layout fixture."""
    data = LAYOUT_FIXTURE.read_bytes()
    at = 13 + struct.unpack_from("<I", data, 9)[0]
    stored_len, raw_len = struct.unpack_from("<II", data, at)
    raw = zlib.decompress(data[at + 8 : at + 8 + stored_len])
    assert len(raw) == raw_len
    events, pos = [], 0
    while pos < len(raw):
        _, event_type, length = struct.unpack_from("<QBI", raw, pos)
        events.append((event_type, raw[pos + 13 : pos + 13 + length]))
        pos += 13 + length
    return events


def replace_one_value(rng, value):
    """`value` with one value somewhere inside it replaced or removed."""
    if isinstance(value, (dict, list)) and value and rng.random() < 0.85:
        copy = dict(value) if isinstance(value, dict) else list(value)
        key = rng.choice(list(copy)) if isinstance(copy, dict) else rng.randrange(len(copy))
        if rng.random() < 0.1:
            del copy[key]
        else:
            copy[key] = replace_one_value(rng, copy[key])
        return copy
    return rng.choice(JUNK)


def flip_bytes(rng, data):
    data = bytearray(data)
    for _ in range(rng.randint(1, 3)):
        data[rng.randrange(len(data))] = rng.randrange(256)
    return bytes(data)


class MutatedRecordings(DecoderTestCase):
    def assert_no_traceback(self, data, modes):
        path = self.write(data)
        for args in modes:
            result = self.run_decoder(path, *args)
            self.assertNotIn("Traceback", result.stdout + result.stderr, args)
            self.assertIn(result.returncode, (0, 1), args)

    def test_no_mutation_of_the_layout_fixture_raises(self):
        rng = random.Random(259)
        originals = fixture_events()
        out = f"--raw-pty={self.tmp / 'o'}"
        modes = [
            [],
            ["--pane=0"],
            ["--pane=5", "--events-only"],
            ["--summary"],
            ["--split-commands", "--convert-escape"],
            [out],
            [out, "--framed", "--pane=5"],
        ]
        # Payloads change and the record framing stays right, so every mutated
        # event in a file is reached.
        for _ in range(4):
            records = []
            for _ in range(150):
                event_type, payload = rng.choice(originals)
                if rng.random() < 0.75:
                    value = msgpack.unpackb(payload, raw=False)
                    payload = msgpack.packb(replace_one_value(rng, value))
                else:
                    payload = flip_bytes(rng, payload)
                records.append(event(event_type, payload))
            self.assert_no_traceback(v3_file([block(b"".join(records))]), modes)

        # Record headers change too.
        region = b"".join(event(t, p) for t, p in originals)
        for _ in range(12):
            self.assert_no_traceback(v3_file([block(flip_bytes(rng, region))]), [[], [out]])


class Headers(DecoderTestCase):
    def assert_header_rejected(self, path, message):
        for args in ([], ["--summary"], ["--events-only"], [f"--raw-pty={self.tmp / 'o'}"]):
            with self.subTest(args=args):
                result = self.run_decoder(path, *args)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertEqual(len(result.stderr.splitlines()), 1, result.stderr)
                self.assertIn(message, result.stderr)

    def test_metadata_written_as_an_array(self):
        self.assert_header_rejected(
            SEEDS / "v3_nan_float_event",
            "Error: the header metadata is not a map with named fields",
        )

    def test_metadata_that_is_not_messagepack(self):
        # 0xc1 is the one byte MessagePack never uses; 0x81 is a cut-off map.
        for blob in (b"\xc1", b"\x81"):
            with self.subTest(blob=blob):
                self.assert_header_rejected(
                    self.write(v2_file([], metadata=blob)),
                    "Error: the header metadata is not valid MessagePack",
                )

    def test_unsupported_version(self):
        result = self.run_decoder(self.write(b"FREC\x04" + bytes(40)))
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "Unsupported version: 4\n")


class HeaderTopology(DecoderTestCase):
    def summary(self, metadata):
        bell = event(0x15, {"BellEvent": {"pane_id": 0, "bell_type": 0}})
        out = self.decode(self.write(v2_file([bell], metadata=metadata)), "--summary")
        # The rest of the summary is still printed.
        self.assertTrue(
            out.endswith("--- Event Counts ---\n  BellEvent           : 1\n"), out
        )
        return out

    def test_wrong_shape_is_reported_on_the_windows_line(self):
        cases = {
            "topology is an integer": ({"initial_topology": 7}, "7"),
            "topology is null": ({"initial_topology": None}, "None"),
            "windows is an integer": ({"initial_topology": {"windows": 3}}, "3"),
            "a window is not a map": ({"initial_topology": {"windows": [{}, 5]}}, "[{}, 5]"),
        }
        for name, (metadata, printed) in cases.items():
            with self.subTest(name):
                self.assertIn(
                    f"  Windows:       unreadable: {printed}\n\n", self.summary(metadata)
                )

    def test_no_topology_is_no_windows(self):
        self.assertIn("  Windows:       0\n\n", self.summary({}))

    def test_malformed_window_is_printed_as_key_value_pairs(self):
        no_tabs = {"window_id": 0, "size": [640, 480]}
        bad_node = one_pane_window(1, 1)
        bad_node["tabs"][0]["pane_tree"]["node"] = 5
        out = self.summary({"initial_topology": {"windows": [no_tabs, bad_node]}})
        self.assertIn(
            "  Windows:       2\n"
            "    window_id=0 size=[640, 480]\n"
            "    window_id=1 position=None size=[640, 480] tabs=[{'tab_id': 0, ",
            out,
        )


class Containers(DecoderTestCase):
    BELL = event(0x15, {"BellEvent": {"pane_id": 0, "bell_type": 0}})
    BELL_LINE = "E0 BellEvent: pane_id=0 bell_type=0"

    def test_v2_fixture(self):
        self.assertEqual(
            self.event_lines(V2_FIXTURE),
            [
                r"E0 PtyOutput: '\x1b[1;32mhello\x1b[0m\r\n'",
                r"E1 PtyInput: 'ls\r'",
                "E2 PaneResize: pane_id=0 cols=120 rows=40",
                "E3 KeyboardInput: window_id=0 pane_id=0 key_name='Ctrl+C' "
                r"modifiers=2 encoded='\x03'",
                "E4 MouseMove: window_id=0 pane_id=0 x=10 y=5 coalesced_count=3",
                "E5 WindowCreate: window_id=1 width_px=800 height_px=600 x=50 y=-50",
            ],
        )

    def test_fuzz_seeds_with_named_headers_decode(self):
        seeds = sorted(p for p in SEEDS.iterdir() if p.name != "v3_nan_float_event")
        self.assertGreaterEqual(len(seeds), 7)
        for seed in seeds:
            with self.subTest(seed=seed.name):
                self.decode(seed)
                self.decode(seed, "--summary")

    def test_v3_without_a_footer(self):
        path = self.write(v3_file([block(self.BELL)], footer=False))
        self.assertIn(f"{self.BELL_LINE}\n", self.run_decoder(path).stdout)
        self.assertEqual(self.run_decoder(path).returncode, 0)
        export = self.run_decoder(path, f"--raw-pty={self.tmp / 'o'}")
        self.assertEqual(export.returncode, 1)
        self.assertIn("no valid footer", export.stderr)

    def test_corrupt_block_with_a_footer(self):
        corrupt = struct.pack("<II", 4, 4) + b"oops"
        path = self.write(v3_file([block(self.BELL), corrupt]))
        for args in ([], ["--summary"]):
            with self.subTest(args=args):
                result = self.run_decoder(path, *args)
                self.assertEqual(result.returncode, 1)
                self.assertIn("bad zlib stream", result.stderr)

    def test_v1(self):
        frame = struct.pack("<QI", 1_500_000, 3) + b"\x1bMa"
        path = self.write(b"FREC\x01" + frame)
        self.assertEqual(self.decode(path), "F0: '\\x1bMa'\n\nTotal frames: 1\n")
        self.assertEqual(
            self.decode(path, "--convert-escape", "--show-timing"),
            "[   1.500s] F0: 'ESCMa'\n\nTotal frames: 1\n",
        )


if __name__ == "__main__":
    unittest.main()
