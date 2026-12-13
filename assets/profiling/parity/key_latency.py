#!/usr/bin/env python3
"""Keystroke latency from a terminal's ``WAYLAND_DEBUG=1`` log and its PTY reads.

For each key press the compositor delivers, four figures are reported (ms):

* ``echo_ms``: from the client's log line for the ``wl_keyboard.key`` press event
  to the first small PTY read by the terminal process afterwards, which is the
  shell's echo arriving (``perf record`` of ``syscalls:sys_exit_read`` with
  ``0 < ret < 8``; a one-byte echo of ``a``, three or four bytes for BackSpace).
* ``total_ms`` (the number to quote): from the press to the first toplevel buffer
  commit at or after that read, before the next press: the frame that shows the
  echoed character.
* ``render_ms`` = ``total_ms - echo_ms``: echo arrival to its frame committed.
* ``first_commit_ms``: from the press to the first toplevel buffer commit after
  it, whatever caused it. It **may precede the echo** (WezTerm commits a frame
  about 0.3 ms after every press, before the echo can have arrived) and is
  reported for reference only.

All of these are client-side; they exclude the compositor's input routing before
the event and its composition and scanout after the commit, which are the same
for every terminal. A commit is a "toplevel buffer commit" when it is a
``wl_surface.commit`` on the toplevel preceded by an ``attach``.

Clocks. libwayland timestamps each line ``[HH:MM:SS.uuuuuu]`` with the UTC time of
day of CLOCK_REALTIME (not local time)::

    [00:59:21.205135] wl_keyboard#47.key(231980, 0, 1, 1)
    [00:59:21.212980]  -> wl_surface#33.attach(wl_buffer#60, 0, 0)
    [00:59:21.213011]  -> wl_surface#33.commit()

``perf record`` cannot stamp tracepoint events with CLOCK_REALTIME on this kernel
(``wrong clockid``); CLOCK_MONOTONIC works. The reads are therefore recorded
with ``-k CLOCK_MONOTONIC`` and moved onto the log's clock using
``monotonic -> realtime`` samples taken just before the first key and just after
the last (interpolated linearly, so NTP slewing in between is followed), then
reduced to the UTC time of day and unwrapped against the log.

Details that matter for the presses:

* A terminal can hold several ``wl_keyboard`` objects (Freminal's clipboard
  worker binds its own), so one physical press arrives on each of them. The
  compositor's ``time`` argument cannot identify it: a virtual keyboard such as
  wtype sends ``time`` 0 on every event and reuses a few key codes. Presses on
  *different* keyboard objects with the same key code are therefore the same
  press when they are logged within DUPLICATE_WINDOW_US of each other (the copies
  arrive microseconds apart), and the earliest log line wins. Presses on the same
  object are always distinct.
* Only state 1 (pressed) counts; releases (0) and compositor repeats (2) do not.
* A press with no qualifying read, or no commit after the read, before the next
  press (or never) is *missed* for that column: a blank value, excluded from the
  statistics.
* Wall-clock timestamps wrap at midnight; the log is unwrapped as it is read.
* Any small read by any thread of the process (not only the PTY reader) counts as
  an echo, so an unrelated one between a press and its echo would shorten
  ``echo_ms``; the reads are kept in the raw directory for inspection.

Usage::

    python3 key_latency.py LOG START END [--expect N] [--reads PERF_SCRIPT_TXT --clock CLOCK_SAMPLES]
    python3 key_latency.py --summary LATENCY_SAMPLES_CSV
    python3 key_latency.py --clock-sample

The first form prints one ``key_index,total_ms,render_ms,echo_ms,first_commit_ms``
row per press in ``LOG[START:END]`` (blank = missed; the first three are blank
without ``--reads``). Toplevel surfaces are identified from the whole log up to
END, as wayland_frames.py does. ``--expect N`` fails unless exactly N distinct
presses were found. ``PERF_SCRIPT_TXT`` is ``perf script -F comm,tid,time,event,trace``
output and ``CLOCK_SAMPLES`` holds ``mono_us,real_us`` lines (``--clock-sample``
prints one). The second form reads the runner's ``latency-samples.csv`` and
prints per-terminal statistics for each figure.
"""

from __future__ import annotations

import csv
import re
import statistics
import sys
import time
from dataclasses import dataclass
from pathlib import Path

from wayland_frames import GET_XDG_SURFACE, REQUEST, NoToplevelError

TIMESTAMP = re.compile(r"^\[(\d+):(\d+):(\d+)\.(\d+)\]")
# `wl_keyboard#N.key(serial, time, key, state)`; an event, so never preceded by `->`.
KEY_EVENT = re.compile(r"wl_keyboard#(\d+)\.key\((\d+),\s*(\d+),\s*(\d+),\s*(\d+)\)")
STATE_PRESSED = 1
# Copies of one press on different wl_keyboard objects are logged within this of
# each other; a real second press of the same key is a human-scale interval away.
DUPLICATE_WINDOW_US = 5_000
MICROSECONDS_PER_SECOND = 1_000_000
MICROSECONDS_PER_DAY = 86_400 * MICROSECONDS_PER_SECOND
HALF_DAY = MICROSECONDS_PER_DAY // 2


@dataclass(frozen=True)
class KeyPress:
    """One press as logged on one keyboard object."""

    line: int  # index of the log line, for ordering
    log_us: int  # unwrapped log timestamp, microseconds
    keyboard: int  # the wl_keyboard object id the event arrived on
    key: int  # the key code (not unique: virtual keyboards reuse a few)


@dataclass(frozen=True)
class BufferCommit:
    """A toplevel commit that follows an attach."""

    line: int
    log_us: int


def parse_timestamp(line: str) -> int | None:
    """Microseconds since midnight from the line's leading `[HH:MM:SS.uuuuuu]`."""
    match = TIMESTAMP.match(line)
    if match is None:
        return None
    hours, minutes, seconds, fraction = match.groups()
    micro = int(fraction.ljust(6, "0")[:6])
    return ((int(hours) * 60 + int(minutes)) * 60 + int(seconds)) * MICROSECONDS_PER_SECOND + micro


class ToplevelRoles:
    """Which wl_surface is the toplevel, replayed from the requests in log order.

    The same rules as wayland_frames.count_frames: a surface is a toplevel only
    between ``get_toplevel`` and the destroy of its surface or ``xdg_surface``, so
    a reused object id is never mistaken for the object that held it before.
    """

    def __init__(self) -> None:
        self.xdg_surface_of: dict[int, int] = {}
        self.toplevels: set[int] = set()
        self.attached: set[int] = set()
        self.identified = False

    def request(self, interface: str, object_id: int, request: str, arguments: str) -> bool | None:
        """Feed one request. Returns True for a toplevel *buffer* commit, False for
        any other commit, and None for every other request."""
        if interface == "xdg_wm_base" and request == "get_xdg_surface":
            created = GET_XDG_SURFACE.search(arguments)
            if created is not None:
                self.xdg_surface_of[int(created.group(1))] = int(created.group(2))
        elif interface == "xdg_surface":
            if request == "get_toplevel" and object_id in self.xdg_surface_of:
                self.toplevels.add(self.xdg_surface_of[object_id])
                self.identified = True
            elif request == "destroy":
                surface = self.xdg_surface_of.pop(object_id, None)
                if surface is not None:
                    self.toplevels.discard(surface)
        elif interface == "wl_surface":
            if request == "attach":
                self.attached.add(object_id)
            elif request == "commit":
                had_buffer = object_id in self.attached
                self.attached.discard(object_id)
                return object_id in self.toplevels and had_buffer
            elif request == "destroy":
                self.toplevels.discard(object_id)
                self.attached.discard(object_id)
                for xdg_id in [x for x, s in self.xdg_surface_of.items() if s == object_id]:
                    del self.xdg_surface_of[xdg_id]
        return None


def parse_log(data: bytes, start: int, end: int) -> tuple[list[KeyPress], list[BufferCommit]]:
    """Key presses and toplevel buffer commits on complete lines of ``data[start:end]``.

    Roles and the timestamp unwrapping are replayed from the beginning of the log
    so they are right at ``start``.
    """
    data = data[:end]
    roles = ToplevelRoles()
    presses: list[KeyPress] = []
    commits: list[BufferCommit] = []
    day_offset = 0
    previous_raw: int | None = None
    position = 0
    index = 0
    while True:
        newline = data.find(b"\n", position)
        if newline < 0:
            break  # an unterminated trailing line is incomplete
        line_start = position
        position = newline + 1
        text = data[line_start:newline].decode("utf-8", "replace")
        index += 1
        raw = parse_timestamp(text)
        if raw is None:
            continue
        # Wall time wrapping past midnight steps backwards by almost a day;
        # small backward steps between threads are not a wrap.
        if previous_raw is not None and previous_raw - raw > HALF_DAY:
            day_offset += MICROSECONDS_PER_DAY
        previous_raw = raw
        log_us = raw + day_offset
        counted = line_start >= start

        request = REQUEST.search(text)
        if request is not None:
            interface, raw_id, name, arguments = request.groups()
            buffer_commit = roles.request(interface, int(raw_id), name, arguments)
            if buffer_commit and counted:
                commits.append(BufferCommit(index, log_us))
            continue
        key_event = KEY_EVENT.search(text)
        if key_event is not None and counted:
            keyboard, _serial, _time_ms, key, state = key_event.groups()
            if int(state) == STATE_PRESSED:
                presses.append(KeyPress(index, log_us, int(keyboard), int(key)))

    if not roles.identified:
        raise NoToplevelError("no toplevel surface identified in the log")
    return presses, commits


def dedupe_presses(presses: list[KeyPress]) -> list[KeyPress]:
    """One entry per physical press, on the earliest log line that carried it.

    A press joins an earlier one when it is on a different keyboard object, has
    the same key code, is within DUPLICATE_WINDOW_US of it and that press has not
    already been seen on this object. When several earlier presses qualify the
    earliest one is taken, which matches the order the copies are delivered in
    (A1, A2, B1, B2 pairs B1 with A1 and B2 with A2). The compositor's ``time``
    is not used: virtual keyboards send 0.
    """
    kept: list[KeyPress] = []
    seen_on: list[set[int]] = []
    for press in sorted(presses, key=lambda p: p.line):
        match: int | None = None
        for index in range(len(kept) - 1, -1, -1):
            if press.log_us - kept[index].log_us > DUPLICATE_WINDOW_US:
                break
            if kept[index].key == press.key and press.keyboard not in seen_on[index]:
                match = index  # keep scanning back: the earliest qualifying one wins
        if match is None:
            kept.append(press)
            seen_on.append({press.keyboard})
        else:
            seen_on[match].add(press.keyboard)
    return kept


def latencies_ms(presses: list[KeyPress], commits: list[BufferCommit]) -> list[float | None]:
    """Per press, milliseconds to the first buffer commit before the next press.

    ``None`` marks a press with no such commit. A commit that sorts before its
    press by a few microseconds (two threads logging) is clamped to zero.
    """
    results: list[float | None] = []
    for index, press in enumerate(presses):
        next_line = presses[index + 1].line if index + 1 < len(presses) else None
        found: float | None = None
        for commit in commits:
            if commit.line <= press.line:
                continue
            if next_line is not None and commit.line >= next_line:
                break
            found = max(commit.log_us - press.log_us, 0) / 1000.0
            break
        results.append(found)
    return results


# `perf script -F comm,tid,time,event,trace`: `<comm> <tid> <seconds>.<usec>: <event>: <ret>`.
# The comm may contain spaces; ret is hex (`0x1`) or decimal.
PERF_READ = re.compile(
    r"^\s*(?P<comm>.+?)\s+(?P<tid>\d+)\s+(?P<sec>\d+)\.(?P<frac>\d+):\s+"
    r"(?:syscalls:sys_exit_read:\s+)?(?:ret=)?(?P<ret>0x[0-9a-fA-F]+|\d+)\s*$"
)
CLOCK_SAMPLE_ATTEMPTS = 11
# An echo is a few bytes (`a` is 1, BackSpace 3 or 4); eventfd and timerfd reads
# return 8 and larger reads are output, not echo.
MAX_ECHO_BYTES = 8
# An echo or its frame more than this after the press (the last press has no
# "next press" to end its window) is not that press's.
MAX_ECHO_WAIT_US = 1_000_000


@dataclass(frozen=True)
class PtyRead:
    """One small read recorded by perf: which thread, and when (CLOCK_MONOTONIC)."""

    comm: str
    tid: int
    mono_us: int
    ret: int


def parse_reads(text: str) -> list[PtyRead]:
    """The reads in `perf script` text; lines that are not a read are skipped."""
    reads: list[PtyRead] = []
    for line in text.splitlines():
        match = PERF_READ.match(line)
        if match is None:
            continue
        micro = int(match.group("frac").ljust(6, "0")[:6])
        ret = int(match.group("ret"), 0)
        if not 0 < ret < MAX_ECHO_BYTES:
            continue  # perf already filters; a longer read is never an echo
        reads.append(
            PtyRead(
                comm=match.group("comm"),
                tid=int(match.group("tid")),
                mono_us=int(match.group("sec")) * MICROSECONDS_PER_SECOND + micro,
                ret=ret,
            )
        )
    return reads


def parse_clock_samples(text: str) -> list[tuple[int, int]]:
    """`mono_us,real_us` lines, sorted by the monotonic reading."""
    samples: list[tuple[int, int]] = []
    for line in text.splitlines():
        parts = line.strip().split(",")
        if len(parts) == 2 and all(part.lstrip("-").isdigit() for part in parts):
            samples.append((int(parts[0]), int(parts[1])))
    return sorted(samples)


def realtime_of(mono_us: int, samples: list[tuple[int, int]]) -> float:
    """CLOCK_REALTIME microseconds at a CLOCK_MONOTONIC reading.

    The offset ``real - mono`` is linearly interpolated (or extrapolated) between
    the first and last sample; one sample gives a constant offset.
    """
    if not samples:
        raise ValueError("no clock samples")
    first_mono, first_real = samples[0]
    first_offset = first_real - first_mono
    if len(samples) == 1 or samples[-1][0] == first_mono:
        return mono_us + first_offset
    last_mono, last_real = samples[-1]
    last_offset = last_real - last_mono
    fraction = (mono_us - first_mono) / (last_mono - first_mono)
    return mono_us + first_offset + (last_offset - first_offset) * fraction


def reads_on_log_clock(
    reads: list[PtyRead], samples: list[tuple[int, int]], reference_us: int
) -> list[int]:
    """Read times in microseconds on the log's unwrapped UTC-time-of-day timeline.

    The log carries only the UTC time of day, so each read is reduced to that and
    placed on the day nearest ``reference_us`` (a press time), which also handles
    a reading that crosses midnight.
    """
    times: list[int] = []
    for read in reads:
        time_of_day = int(round(realtime_of(read.mono_us, samples))) % MICROSECONDS_PER_DAY
        day = round((reference_us - time_of_day) / MICROSECONDS_PER_DAY)
        times.append(time_of_day + day * MICROSECONDS_PER_DAY)
    return sorted(times)


@dataclass(frozen=True)
class PressTiming:
    """The four figures for one press; None marks a missed one."""

    total_ms: float | None
    render_ms: float | None
    echo_ms: float | None
    first_commit_ms: float | None


def press_timings(
    presses: list[KeyPress], commits: list[BufferCommit], read_times_us: list[int] | None
) -> list[PressTiming]:
    """Per press: echo (first qualifying read), total (first commit at or after
    it) and render (their difference), each limited to the time before the next
    press, plus the first-commit figure of latencies_ms. ``read_times_us`` is
    already on the log's timeline; None leaves the first three blank."""
    first_commit = latencies_ms(presses, commits)
    timings: list[PressTiming] = []
    for index, press in enumerate(presses):
        limit = press.log_us + MAX_ECHO_WAIT_US
        if index + 1 < len(presses):
            limit = min(limit, presses[index + 1].log_us)
        echo = total = render = None
        if read_times_us is not None:
            read = next(
                (t for t in read_times_us if press.log_us <= t < limit),
                None,
            )
            if read is not None:
                echo = (read - press.log_us) / 1000.0
                commit = next(
                    (c for c in commits if read <= c.log_us < limit),
                    None,
                )
                if commit is not None:
                    total = (commit.log_us - press.log_us) / 1000.0
                    render = total - echo
        timings.append(PressTiming(total, render, echo, first_commit[index]))
    return timings


def key_timings(
    data: bytes,
    start: int,
    end: int,
    reads: list[PtyRead] | None = None,
    clock_samples: list[tuple[int, int]] | None = None,
) -> list[PressTiming]:
    """The timing of every distinct press in ``data[start:end]``, in log order."""
    presses, commits = parse_log(data, start, end)
    unique = dedupe_presses(presses)
    read_times: list[int] | None = None
    if reads is not None:
        if not clock_samples:
            raise ValueError("reads need clock samples to be placed on the log's clock")
        read_times = reads_on_log_clock(reads, clock_samples, unique[0].log_us) if unique else []
    return press_timings(unique, commits, read_times)


def key_latencies(data: bytes, start: int, end: int) -> list[float | None]:
    """The first-commit latency of every distinct press in ``data[start:end]``."""
    return [t.first_commit_ms for t in key_timings(data, start, end)]


def clock_sample() -> tuple[int, int]:
    """One `(mono_us, real_us)` pair, from the tightest of several readings."""
    best: tuple[int, int, int] | None = None
    for _ in range(CLOCK_SAMPLE_ATTEMPTS):
        before = time.clock_gettime_ns(time.CLOCK_REALTIME)
        mono = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
        after = time.clock_gettime_ns(time.CLOCK_REALTIME)
        gap = after - before
        if best is None or gap < best[0]:
            best = (gap, mono, (before + after) // 2)
    assert best is not None
    return best[1] // 1000, best[2] // 1000


def percentile(values: list[float], fraction: float) -> float:
    """Linear-interpolated percentile (0 <= fraction <= 1) of a non-empty list."""
    ordered = sorted(values)
    if len(ordered) == 1:
        return ordered[0]
    rank = fraction * (len(ordered) - 1)
    lower = int(rank)
    upper = min(lower + 1, len(ordered) - 1)
    return ordered[lower] + (ordered[upper] - ordered[lower]) * (rank - lower)


@dataclass(frozen=True)
class Summary:
    n: int
    missed: int
    median: float | None
    p90: float | None
    iqr: float | None
    minimum: float | None
    maximum: float | None


def summarise(samples: list[float | None]) -> Summary:
    """Statistics over the measured latencies; missed ones are counted, not used."""
    measured = [s for s in samples if s is not None]
    missed = len(samples) - len(measured)
    if not measured:
        return Summary(0, missed, None, None, None, None, None)
    return Summary(
        n=len(measured),
        missed=missed,
        median=statistics.median(measured),
        p90=percentile(measured, 0.90),
        iqr=percentile(measured, 0.75) - percentile(measured, 0.25),
        minimum=min(measured),
        maximum=max(measured),
    )


@dataclass(frozen=True)
class SampleRow:
    """One line of latency-samples.csv."""

    terminal: str
    repeat: str
    key_index: int
    total_ms: float | None
    render_ms: float | None
    echo_ms: float | None
    first_commit_ms: float | None


CSV_FIELDS = ("terminal", "repeat", "key_index", "total_ms", "render_ms", "echo_ms", "first_commit_ms")
# (field, heading) in the order the summary prints them.
METRICS = (
    ("total_ms", "total: press to the frame showing the echo (the number to quote)"),
    ("render_ms", "render: echo arrival to that frame's commit"),
    ("echo_ms", "echo: press to the shell's echo read from the PTY"),
    ("first_commit_ms", "first_commit: press to the first buffer commit (may precede the echo; reference only)"),
)


def _cell(value: float | None) -> str:
    return "n/a" if value is None else f"{value:.2f}"


def _metric_table(rows: list[SampleRow], field: str) -> list[str]:
    order: list[str] = []
    by_terminal: dict[str, list[float | None]] = {}
    by_repeat: dict[str, dict[str, list[float | None]]] = {}
    for row in rows:
        value = getattr(row, field)
        if row.terminal not in by_terminal:
            order.append(row.terminal)
            by_terminal[row.terminal] = []
            by_repeat[row.terminal] = {}
        by_terminal[row.terminal].append(value)
        by_repeat[row.terminal].setdefault(row.repeat, []).append(value)
    # At least ten wide, which fits the default terminals; a longer name such as
    # `freminal-base` widens the column so every row stays aligned.
    width = max([10, *(len(name) for name in order)])
    lines = [
        f"{'terminal':<{width}} {'n':>5} {'missed':>6} {'median':>8} {'p90':>8} {'iqr':>8} {'min':>8} {'max':>8}  repeat medians"
    ]
    for terminal in order:
        summary = summarise(by_terminal[terminal])
        repeat_medians = " ".join(
            _cell(summarise(values).median) for _, values in sorted(by_repeat[terminal].items())
        )
        lines.append(
            f"{terminal:<{width}} {summary.n:>5} {summary.missed:>6} {_cell(summary.median):>8} "
            f"{_cell(summary.p90):>8} {_cell(summary.iqr):>8} {_cell(summary.minimum):>8} "
            f"{_cell(summary.maximum):>8}  {repeat_medians}"
        )
    return lines


def format_summary(rows: list[SampleRow]) -> str:
    """One per-terminal table for each figure, in milliseconds."""
    lines = ["keystroke latency, client side (ms)"]
    for field, heading in METRICS:
        lines += ["", heading]
        lines += _metric_table(rows, field)
    return "\n".join(lines) + "\n"


def read_samples(path: Path) -> list[SampleRow]:
    rows: list[SampleRow] = []

    def number(text: str) -> float | None:
        text = text.strip()
        return float(text) if text else None

    with path.open(newline="", encoding="utf-8") as handle:
        for record in csv.DictReader(handle):
            rows.append(
                SampleRow(
                    terminal=record["terminal"],
                    repeat=record["repeat"],
                    key_index=int(record["key_index"]),
                    total_ms=number(record["total_ms"]),
                    render_ms=number(record["render_ms"]),
                    echo_ms=number(record["echo_ms"]),
                    first_commit_ms=number(record["first_commit_ms"]),
                )
            )
    return rows


def _row(index: int, timing: PressTiming) -> str:
    cells = [timing.total_ms, timing.render_ms, timing.echo_ms, timing.first_commit_ms]
    return f"{index}," + ",".join("" if c is None else f"{c:.3f}" for c in cells)


USAGE = (
    "usage: key_latency.py LOG START END [--expect N] [--reads PERF_SCRIPT_TXT --clock CLOCK_SAMPLES]\n"
    "       key_latency.py --summary LATENCY_SAMPLES_CSV\n"
    "       key_latency.py --clock-sample"
)


def main(argv: list[str]) -> int:
    args = argv[1:]
    if args == ["--clock-sample"]:
        mono, real = clock_sample()
        print(f"{mono},{real}")
        return 0
    if len(args) == 2 and args[0] == "--summary":
        try:
            rows = read_samples(Path(args[1]))
        except (OSError, KeyError, ValueError) as error:
            print(f"cannot read {args[1]}: {error}", file=sys.stderr)
            return 1
        sys.stdout.write(format_summary(rows))
        return 0
    options: dict[str, str] = {}
    positional: list[str] = []
    iterator = iter(args)
    for argument in iterator:
        if argument in ("--expect", "--reads", "--clock"):
            value = next(iterator, None)
            if value is None:
                print(f"{argument} needs a value\n{USAGE}", file=sys.stderr)
                return 2
            options[argument] = value
        else:
            positional.append(argument)
    if len(positional) != 3 or ("--reads" in options) != ("--clock" in options):
        print(USAGE, file=sys.stderr)
        return 2
    try:
        start, end = int(positional[1]), int(positional[2])
        expect = int(options["--expect"]) if "--expect" in options else None
    except ValueError:
        print("START, END and --expect must be integers", file=sys.stderr)
        return 2
    if start < 0 or end < start:
        print("require 0 <= START <= END", file=sys.stderr)
        return 2
    log = positional[0]
    try:
        data = Path(log).read_bytes()
        reads = clock = None
        if "--reads" in options:
            reads = parse_reads(Path(options["--reads"]).read_text(encoding="utf-8", errors="replace"))
            clock = parse_clock_samples(Path(options["--clock"]).read_text(encoding="utf-8"))
            if not reads:
                print(f"{options['--reads']}: no PTY reads were recorded", file=sys.stderr)
                return 1
        timings = key_timings(data, start, end, reads, clock)
    except OSError as error:
        print(f"cannot read: {error}", file=sys.stderr)
        return 1
    except NoToplevelError as error:
        print(f"{log}: {error}", file=sys.stderr)
        return 1
    except ValueError as error:
        print(f"{log}: {error}", file=sys.stderr)
        return 1
    if expect is not None and len(timings) != expect:
        print(f"{log}: expected {expect} distinct key presses, found {len(timings)}", file=sys.stderr)
        return 1
    if not timings:
        print(f"{log}: no key press in the interval", file=sys.stderr)
        return 1
    for index, timing in enumerate(timings, start=1):
        print(_row(index, timing))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
