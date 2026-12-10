#!/usr/bin/env python3
"""Count a terminal's Wayland surface commits from a ``WAYLAND_DEBUG=1`` log.

libwayland logs every request and event the client handles, one line each::

    [23:21:35.449011] {Default Queue}  -> wl_display#1.get_registry(new id wl_registry#2)

Requests carry an ``->`` marker; events do not. The ``{Queue}`` part may be
absent or different, so only the request itself is parsed. Terminals also commit
cursor and sub-surface surfaces, so the commits that matter are those on a
*toplevel* surface: one passed to ``xdg_wm_base.get_xdg_surface`` whose
``xdg_surface`` later had ``get_toplevel`` requested.

A toplevel commit that follows an ``attach`` is a frame handed to the
compositor with a new buffer; that count is the terminal's presented frames.
A commit with no new buffer (damage or a state change only) is not a frame.

Usage::

    python3 wayland_frames.py LOG START END

``START`` and ``END`` are byte offsets into LOG. Surface roles are identified
from the whole log up to ``END``, but only complete lines that start at or after
``START`` and end at or before ``END`` are counted, so a line cut by either
offset is excluded rather than half-counted. Prints one CSV line::

    toplevel_commits,toplevel_buffer_commits,frame_callbacks,all_commits
"""

from __future__ import annotations

import re
import sys
from pathlib import Path
from typing import NamedTuple

# `->` marks a request. Events (no arrow) must never be mistaken for requests:
# `wl_surface#5.enter(...)` is the compositor talking, not the client.
REQUEST = re.compile(r"->\s+(\w+)#(\d+)\.(\w+)\((.*)")
GET_XDG_SURFACE = re.compile(r"new id xdg_surface#(\d+),\s*wl_surface#(\d+)")


class FrameCounts(NamedTuple):
    toplevel_commits: int
    toplevel_buffer_commits: int
    frame_callbacks: int
    all_commits: int


class NoToplevelError(ValueError):
    """The log never identified a toplevel surface, so nothing can be counted."""


def count_frames(data: bytes, start: int, end: int) -> FrameCounts:
    """Count commits in ``data[start:end]``, identifying roles from ``data[:end]``.

    Requests are replayed in log order, so a surface is a toplevel only between
    ``get_toplevel`` and the destroy of its surface or ``xdg_surface``; a reused
    object id is never mistaken for the object that held it before.
    """
    data = data[:end]
    # xdg_surface id -> wl_surface id, and the wl_surfaces that are toplevels.
    xdg_surface_of: dict[int, int] = {}
    toplevels: set[int] = set()
    # wl_surfaces with an attach since their previous commit.
    attached: set[int] = set()
    identified = False
    toplevel_commits = toplevel_buffer_commits = frame_callbacks = all_commits = 0

    position = 0
    while True:
        newline = data.find(b"\n", position)
        if newline < 0:
            break  # an unterminated trailing line is incomplete
        line_start, line_end = position, newline + 1
        position = line_end
        match = REQUEST.search(data[line_start:newline].decode("utf-8", "replace"))
        if match is None:
            continue
        interface, raw_id, request, arguments = match.groups()
        object_id = int(raw_id)
        counted = line_start >= start

        if interface == "xdg_wm_base" and request == "get_xdg_surface":
            created = GET_XDG_SURFACE.search(arguments)
            if created is not None:
                xdg_surface_of[int(created.group(1))] = int(created.group(2))
        elif interface == "xdg_surface":
            if request == "get_toplevel" and object_id in xdg_surface_of:
                toplevels.add(xdg_surface_of[object_id])
                identified = True
            elif request == "destroy":
                surface = xdg_surface_of.pop(object_id, None)
                if surface is not None:
                    toplevels.discard(surface)
        elif interface == "wl_surface":
            is_toplevel = object_id in toplevels
            if request == "attach":
                attached.add(object_id)
            elif request == "frame":
                if counted and is_toplevel:
                    frame_callbacks += 1
            elif request == "commit":
                had_buffer = object_id in attached
                attached.discard(object_id)
                if counted:
                    all_commits += 1
                    if is_toplevel:
                        toplevel_commits += 1
                        if had_buffer:
                            toplevel_buffer_commits += 1
            elif request == "destroy":
                toplevels.discard(object_id)
                attached.discard(object_id)
                for xdg_id in [
                    xdg_id
                    for xdg_id, surface in xdg_surface_of.items()
                    if surface == object_id
                ]:
                    del xdg_surface_of[xdg_id]

    if not identified:
        raise NoToplevelError("no toplevel surface identified in the log")
    return FrameCounts(
        toplevel_commits, toplevel_buffer_commits, frame_callbacks, all_commits
    )


def main(argv: list[str]) -> int:
    if len(argv) != 4:
        print("usage: wayland_frames.py LOG START END", file=sys.stderr)
        return 2
    try:
        start, end = int(argv[2]), int(argv[3])
    except ValueError:
        print("START and END must be integer byte offsets", file=sys.stderr)
        return 2
    if start < 0 or end < start:
        print("require 0 <= START <= END", file=sys.stderr)
        return 2
    try:
        counts = count_frames(Path(argv[1]).read_bytes(), start, end)
    except OSError as error:
        print(f"cannot read {argv[1]}: {error}", file=sys.stderr)
        return 1
    except NoToplevelError as error:
        print(f"{argv[1]}: {error}", file=sys.stderr)
        return 1
    print(",".join(str(value) for value in counts))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
