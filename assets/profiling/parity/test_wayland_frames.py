#!/usr/bin/env python3
"""Deterministic tests for wayland_frames.py.

Run with: python3 -m unittest assets/profiling/parity/test_wayland_frames.py
(or `python3 test_wayland_frames.py` from this directory).
"""

from __future__ import annotations

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import wayland_frames

QUEUE = "{Default Queue}"


def request(text: str, queue: str | None = QUEUE) -> str:
    """A libwayland client request line."""
    prefix = "[23:21:35.449011] "
    if queue is not None:
        prefix += queue + "  "
    return f"{prefix}-> {text}\n"


def event(text: str) -> str:
    """A libwayland event line: no arrow."""
    return f"[23:21:35.449011] {QUEUE} {text}\n"


def toplevel(surface: int, xdg_surface: int, queue: str | None = QUEUE) -> list[str]:
    """The requests that make wl_surface#`surface` a toplevel."""
    return [
        request(
            f"xdg_wm_base#9.get_xdg_surface(new id xdg_surface#{xdg_surface}, "
            f"wl_surface#{surface})",
            queue,
        ),
        request(
            f"xdg_surface#{xdg_surface}.get_toplevel(new id xdg_toplevel#{xdg_surface + 1})",
            queue,
        ),
    ]


def commit(surface: int) -> str:
    return request(f"wl_surface#{surface}.commit()")


def attach(surface: int, buffer: int = 40) -> str:
    return request(f"wl_surface#{surface}.attach(wl_buffer#{buffer}, 0, 0)")


def frame(surface: int, callback: int = 50) -> str:
    return request(f"wl_surface#{surface}.frame(new id wl_callback#{callback})")


def encode(lines: list[str]) -> bytes:
    return "".join(lines).encode("utf-8")


def count(lines: list[str], start: int = 0, end: int | None = None) -> tuple[int, ...]:
    data = encode(lines)
    return tuple(wayland_frames.count_frames(data, start, len(data) if end is None else end))


class ToplevelCountTests(unittest.TestCase):
    def test_only_toplevel_commits_are_counted_as_toplevel(self) -> None:
        lines = [
            *toplevel(5, 12),
            attach(5),
            commit(5),
            attach(5),
            commit(5),
        ]
        self.assertEqual(count(lines), (2, 2, 0, 2))

    def test_cursor_and_sub_surface_commits_are_excluded_from_toplevel_counts(
        self,
    ) -> None:
        lines = [
            *toplevel(5, 12),
            # A cursor surface and a sub-surface: committed, never given a role.
            request("wl_compositor#4.create_surface(new id wl_surface#30)"),
            attach(30),
            commit(30),
            request("wl_subcompositor#6.get_subsurface(new id wl_subsurface#31, wl_surface#32, wl_surface#5)"),
            attach(32),
            commit(32),
            attach(5),
            commit(5),
            frame(30),
            frame(5),
        ]
        self.assertEqual(count(lines), (1, 1, 1, 3))

    def test_attach_then_commit_is_a_buffer_commit_and_a_bare_commit_is_not(
        self,
    ) -> None:
        lines = [
            *toplevel(5, 12),
            attach(5),
            commit(5),
            commit(5),  # no attach since the previous commit
            commit(5),
            attach(5),
            commit(5),
        ]
        self.assertEqual(count(lines), (4, 2, 0, 4))

    def test_attach_on_another_surface_does_not_make_a_buffer_commit(self) -> None:
        lines = [*toplevel(5, 12), attach(30), commit(5)]
        self.assertEqual(count(lines), (1, 0, 0, 1))

    def test_frame_callbacks_are_counted_on_toplevels_only(self) -> None:
        lines = [*toplevel(5, 12), frame(5), frame(5, 51), frame(30)]
        self.assertEqual(count(lines), (0, 0, 2, 0))

    def test_events_are_not_mistaken_for_requests(self) -> None:
        lines = [
            *toplevel(5, 12),
            event("wl_surface#5.commit()"),
            event("wl_surface#5.enter(wl_output#7)"),
            event("wl_callback#50.done(1234)"),
            attach(5),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 1, 0, 1))

    def test_lines_without_a_queue_tag_parse(self) -> None:
        lines = [
            *toplevel(5, 12, queue=None),
            request("wl_surface#5.attach(wl_buffer#40, 0, 0)", queue=None),
            request("wl_surface#5.commit()", queue=None),
        ]
        self.assertEqual(count(lines), (1, 1, 0, 1))

    def test_a_different_queue_tag_parses(self) -> None:
        lines = [
            *toplevel(5, 12, queue="{Queue 0x55d0c0a2b1c0}"),
            request("wl_surface#5.attach(wl_buffer#40, 0, 0)", queue="{Queue 0x55d0c0a2b1c0}"),
            request("wl_surface#5.commit()", queue="{Queue 0x55d0c0a2b1c0}"),
        ]
        self.assertEqual(count(lines), (1, 1, 0, 1))

    def test_unrelated_lines_are_ignored(self) -> None:
        lines = [
            "Gdk-Message: something on stderr\n",
            *toplevel(5, 12),
            "\n",
            attach(5),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 1, 0, 1))


class WindowTests(unittest.TestCase):
    def setUp(self) -> None:
        self.setup = toplevel(5, 12)
        self.body = [attach(5), commit(5), attach(5), commit(5), attach(5), commit(5)]
        self.lines = [*self.setup, *self.body]
        self.offsets = [0]
        for line in self.lines:
            self.offsets.append(self.offsets[-1] + len(line.encode("utf-8")))

    def test_window_counts_only_lines_inside_it(self) -> None:
        # Window covers exactly the last two attach+commit pairs.
        start = self.offsets[len(self.setup) + 2]
        self.assertEqual(count(self.lines, start=start), (2, 2, 0, 2))

    def test_attach_before_the_window_still_makes_the_first_commit_a_buffer_commit(
        self,
    ) -> None:
        # The window opens between the attach and its commit: the commit is
        # inside, the attach is not, and state carries across the boundary.
        start = self.offsets[len(self.setup) + 1]
        self.assertEqual(count(self.lines, start=start), (3, 3, 0, 3))

    def test_line_straddling_start_is_excluded(self) -> None:
        # START falls one byte into the first commit line.
        first_commit = len(self.setup) + 1
        start = self.offsets[first_commit] + 1
        self.assertEqual(count(self.lines, start=start), (2, 2, 0, 2))

    def test_line_straddling_end_is_excluded(self) -> None:
        # END falls one byte before the end of the last commit line.
        end = self.offsets[-1] - 1
        self.assertEqual(count(self.lines, end=end), (2, 2, 0, 2))

    def test_unterminated_trailing_line_is_incomplete(self) -> None:
        data = encode(self.lines) + b"[23:21:35.449011] -> wl_surface#5.commit()"
        counts = wayland_frames.count_frames(data, 0, len(data))
        self.assertEqual(tuple(counts), (3, 3, 0, 3))

    def test_roles_are_identified_from_the_log_before_start(self) -> None:
        # The toplevel is created before START; commits after START still count
        # as toplevel because identification reads the whole log up to END.
        start = self.offsets[len(self.setup)]
        self.assertEqual(count(self.lines, start=start), (3, 3, 0, 3))


class IdReuseTests(unittest.TestCase):
    def test_a_reused_surface_id_after_destroy_is_not_a_toplevel(self) -> None:
        lines = [
            *toplevel(5, 12),
            attach(5),
            commit(5),
            request("xdg_toplevel#13.destroy()"),
            request("xdg_surface#12.destroy()"),
            request("wl_surface#5.destroy()"),
            # Id 5 now names a plain surface that is never given a role.
            request("wl_compositor#4.create_surface(new id wl_surface#5)"),
            attach(5),
            commit(5),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 1, 0, 3))

    def test_destroying_only_the_xdg_surface_ends_the_toplevel_role(self) -> None:
        lines = [
            *toplevel(5, 12),
            commit(5),
            request("xdg_surface#12.destroy()"),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 0, 0, 2))

    def test_destroying_only_the_wl_surface_ends_the_toplevel_role(self) -> None:
        lines = [
            *toplevel(5, 12),
            commit(5),
            request("wl_surface#5.destroy()"),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 0, 0, 2))

    def test_a_reused_xdg_surface_id_binds_to_its_new_surface(self) -> None:
        lines = [
            *toplevel(5, 12),
            request("xdg_surface#12.destroy()"),
            request("wl_surface#5.destroy()"),
            *toplevel(7, 12),
            commit(5),
            commit(7),
        ]
        self.assertEqual(count(lines), (1, 0, 0, 2))

    def test_pending_attach_does_not_leak_to_a_reused_surface_id(self) -> None:
        lines = [
            *toplevel(5, 12),
            attach(5),
            request("xdg_surface#12.destroy()"),
            request("wl_surface#5.destroy()"),
            *toplevel(5, 14),
            commit(5),
        ]
        self.assertEqual(count(lines), (1, 0, 0, 1))


class NoToplevelTests(unittest.TestCase):
    def test_a_log_with_no_toplevel_is_an_error(self) -> None:
        data = encode([attach(30), commit(30)])
        with self.assertRaises(wayland_frames.NoToplevelError):
            wayland_frames.count_frames(data, 0, len(data))

    def test_get_xdg_surface_without_get_toplevel_is_not_a_toplevel(self) -> None:
        data = encode(
            [
                request(
                    "xdg_wm_base#9.get_xdg_surface(new id xdg_surface#12, wl_surface#5)"
                ),
                commit(5),
            ]
        )
        with self.assertRaises(wayland_frames.NoToplevelError):
            wayland_frames.count_frames(data, 0, len(data))

    def test_a_toplevel_created_after_end_is_not_identified(self) -> None:
        lines = [commit(5), *toplevel(5, 12)]
        data = encode(lines)
        end = len(lines[0].encode("utf-8"))
        with self.assertRaises(wayland_frames.NoToplevelError):
            wayland_frames.count_frames(data, 0, end)


class CommandLineTests(unittest.TestCase):
    def run_main(self, log_bytes: bytes, *offsets: str) -> tuple[int, str, str]:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "terminal.stderr.log"
            path.write_bytes(log_bytes)
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                status = wayland_frames.main(["wayland_frames.py", str(path), *offsets])
        return status, out.getvalue(), err.getvalue()

    def test_prints_one_csv_line_in_the_documented_order(self) -> None:
        data = encode([*toplevel(5, 12), frame(5), attach(5), commit(5), commit(30)])
        status, out, _ = self.run_main(data, "0", str(len(data)))
        self.assertEqual(status, 0)
        self.assertEqual(out, "1,1,1,2\n")

    def test_no_toplevel_exits_non_zero_with_a_message(self) -> None:
        data = encode([commit(30)])
        status, out, err = self.run_main(data, "0", str(len(data)))
        self.assertEqual(status, 1)
        self.assertEqual(out, "")
        self.assertIn("no toplevel surface identified", err)

    def test_bad_offsets_are_rejected(self) -> None:
        data = encode([*toplevel(5, 12)])
        self.assertEqual(self.run_main(data, "x", "5")[0], 2)
        self.assertEqual(self.run_main(data, "9", "5")[0], 2)
        self.assertEqual(self.run_main(data, "-1", "5")[0], 2)

    def test_wrong_argument_count_is_rejected(self) -> None:
        self.assertEqual(self.run_main(b"", "0")[0], 2)

    def test_missing_log_is_an_error(self) -> None:
        err = io.StringIO()
        with redirect_stderr(err):
            status = wayland_frames.main(["wayland_frames.py", "/nonexistent/log", "0", "1"])
        self.assertEqual(status, 1)
        self.assertIn("cannot read", err.getvalue())


if __name__ == "__main__":
    unittest.main()
