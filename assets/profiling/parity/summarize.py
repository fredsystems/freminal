#!/usr/bin/env python3
"""Summarize paired terminal parity measurements deterministically.

The default output is the paired task-clock delta per workload. With
``--frames`` it is followed by a per-workload, per-terminal table of medians for
the steady-workload pass: CPU, user/system split, wakeups, and the frame and
commit rates counted from a Wayland protocol log.

The terminals summarised are the ones the samples contain: any set of two or
more of ``freminal``, ``freminal-base`` (a second Freminal build), ``wezterm``
and ``ghostty`` that includes a Freminal build. The default three-terminal set
(``freminal``, ``wezterm``, ``ghostty``) reports one worst-peer row per
workload, exactly as it always has. Any other set also reports, after those
rows, a paired delta for every pair of a Freminal build against another selected
terminal: ``freminal`` against ``freminal-base`` first, then each Freminal build
against each peer.

A workload that counts its own lines (the capture CSV's ``lines`` and
``lines_wall_seconds`` columns) also gets per-line figures: lines per second and
CPU milliseconds per million lines. They are paired like the ms/s figures but
reported in a section of their own, after the existing report, with the same
interval and no materiality floor. A capture without those columns, or a
workload without a counter, produces exactly the output it always did.

``--threads`` adds a per-thread table (CPU per thread name) from the capture's
threads CSV. Samples that carry the Freminal reader thread's read-syscall count
also get a small table of reads per second and bytes per read.
"""

from __future__ import annotations

import argparse
import csv
import random
import statistics
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import NamedTuple

BOOTSTRAP_SEED = 125
BOOTSTRAP_RESAMPLES = 10_000
MATERIAL_FLOOR_MS_PER_SECOND = 0.5
# A bootstrap percentile interval over fewer paired samples than this is only
# the spread of the resampled values, not a meaningful 95% confidence interval.
# Screening (3 repeats) therefore reports a "range"; confirmation (7) a "ci95".
MIN_PAIRS_FOR_CI95 = 5
# Canonical order of the terminals a run can measure; ``freminal-base`` is the
# second Freminal build and sits right after the first.
TERMINAL_ORDER = ("freminal", "freminal-base", "wezterm", "ghostty")
FREMINAL_BUILDS = ("freminal", "freminal-base")
PEERS = ("wezterm", "ghostty")
# The set a run measures unless told otherwise. It alone gets the worst-peer rows
# and nothing else, so its output is the same as before a second build existed.
DEFAULT_TERMINALS = frozenset(("freminal", "wezterm", "ghostty"))
NOT_AVAILABLE = "n/a"


@dataclass(frozen=True)
class Sample:
    repeat: int
    workload: str
    terminal: str
    wall_seconds: float
    task_clock_ms: float
    # Optional capture columns. The user/system split comes from /proc tick
    # counts, so it is only as fine as one clock tick; task_clock_ms is the
    # precise total. A blank cell means the metric was not collected.
    user_task_clock_ms: float | None = None
    kernel_task_clock_ms: float | None = None
    wakeups: float | None = None
    # PTY grid the terminal delivered, recorded per sample. Terminals get the
    # same pixel area but differ in cell metrics, so these differ per terminal.
    grid_rows: int | None = None
    grid_cols: int | None = None
    # Lines the workload wrote over the measured interval and that interval's
    # length. The interval is the one the line counter was read over, so it is
    # used only for the per-line figures; ``wall_seconds`` is still what every
    # ms/s figure divides by.
    lines: float | None = None
    lines_wall_seconds: float | None = None
    # Bytes the terminal read from the PTY over the line interval, and the
    # number of read syscalls the Freminal reader thread made over the nominal
    # interval. Both are blank when the workload or terminal has no such figure.
    bytes: float | None = None
    reader_reads: float | None = None

    @property
    def task_clock_ms_per_second(self) -> float:
        return self.task_clock_ms / self.wall_seconds

    @property
    def lines_per_second(self) -> float | None:
        if not self.lines or not self.lines_wall_seconds:
            return None
        return self.lines / self.lines_wall_seconds

    @property
    def cpu_ms_per_million_lines(self) -> float | None:
        """CPU per million lines, as a ratio of two rates.

        The task clock covers perf's nominal window and the lines the measured
        window, so neither is divided by the other's interval: it is the task
        clock rate over the line rate.
        """
        lines_rate = self.lines_per_second
        if lines_rate is None:
            return None
        return self.task_clock_ms_per_second / lines_rate * 1_000_000.0


@dataclass(frozen=True)
class FrameCount:
    """Protocol-log counts for one workload x terminal over ``wall_seconds``."""

    workload: str
    terminal: str
    wall_seconds: float
    toplevel_commits: int
    toplevel_buffer_commits: int
    frame_callbacks: int
    all_commits: int


def optional_int(row: dict[str, str], key: str) -> int | None:
    """An integer cell, or None when the column is absent or the cell blank."""
    value = optional_float(row, key)
    return None if value is None else int(value)


def optional_float(row: dict[str, str], key: str) -> float | None:
    """A numeric cell, or None when the column is absent or the cell blank.

    ``perf`` prints ``<not counted>`` or ``<not supported>`` for a counter it
    could not read; that is also "not collected", not a number.
    """
    value = (row.get(key) or "").strip()
    if not value or value.startswith("<"):
        return None
    return float(value)


def read_samples(path: Path) -> list[Sample]:
    """Read the columns this summary needs.

    The capture CSV also carries cycles, GPU time, ``gpu_status`` and
    ``exited_tids``; ``DictReader`` ignores every column not named below, so
    adding capture columns never breaks the summary, and a CSV written before
    the line columns existed reads with both as None.
    """
    with path.open(newline="", encoding="utf-8") as handle:
        rows = csv.DictReader(handle)
        return [
            Sample(
                repeat=int(row["repeat"]),
                workload=row["workload"],
                terminal=row["terminal"],
                wall_seconds=float(row["wall_seconds"]),
                task_clock_ms=float(row["task_clock_ms"]),
                user_task_clock_ms=optional_float(row, "user_task_clock_ms"),
                kernel_task_clock_ms=optional_float(row, "kernel_task_clock_ms"),
                wakeups=optional_float(row, "wakeups"),
                grid_rows=optional_int(row, "grid_rows"),
                grid_cols=optional_int(row, "grid_cols"),
                lines=optional_float(row, "lines"),
                lines_wall_seconds=optional_float(row, "lines_wall_seconds"),
                bytes=optional_float(row, "bytes"),
                reader_reads=optional_float(row, "reader_reads"),
            )
            for row in rows
        ]


@dataclass(frozen=True)
class ThreadCpu:
    """One thread's CPU time over one sample's measured interval."""

    workload: str
    terminal: str
    repeat: int
    tid: int
    comm: str
    cpu_ms: float


def read_threads(path: Path) -> list[ThreadCpu]:
    """Read the per-thread CSV written beside the samples CSV by run-matrix.sh."""
    with path.open(newline="", encoding="utf-8") as handle:
        return [
            ThreadCpu(
                workload=row["workload"],
                terminal=row["terminal"],
                repeat=int(row["repeat"]),
                tid=int(row["tid"]),
                comm=row["comm"],
                cpu_ms=float(row["cpu_ms"]),
            )
            for row in csv.DictReader(handle)
        ]


def read_frames(path: Path) -> list[FrameCount]:
    """Read the steady frame-pass CSV written by ``run-matrix.sh steady``."""
    with path.open(newline="", encoding="utf-8") as handle:
        return [
            FrameCount(
                workload=row["workload"],
                terminal=row["terminal"],
                wall_seconds=float(row["wall_seconds"]),
                toplevel_commits=int(row["toplevel_commits"]),
                toplevel_buffer_commits=int(row["toplevel_buffer_commits"]),
                frame_callbacks=int(row["frame_callbacks"]),
                all_commits=int(row["all_commits"]),
            )
            for row in csv.DictReader(handle)
        ]


def percentile(sorted_values: list[float], fraction: float) -> float:
    index = round((len(sorted_values) - 1) * fraction)
    return sorted_values[index]


def bootstrap_median_interval(values: list[float]) -> tuple[float, float]:
    rng = random.Random(BOOTSTRAP_SEED)
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values)))
        for _ in range(BOOTSTRAP_RESAMPLES)
    )
    return percentile(medians, 0.025), percentile(medians, 0.975)


class PairedInterval(NamedTuple):
    """Paired median and bootstrap bounds of ``subject - reference``, unit-free."""

    n_pairs: int
    median: float
    # `ci95` for a real 95% interval, `range` when there are too few pairs.
    interval_kind: str
    low: float
    high: float


def paired_interval(
    subject: dict[int, float], reference: dict[int, float]
) -> PairedInterval:
    """Pair ``subject - reference`` by repeat ID over the subject's repeats."""
    deltas = [subject[repeat] - reference[repeat] for repeat in sorted(subject)]
    low, high = bootstrap_median_interval(deltas)
    return PairedInterval(
        n_pairs=len(deltas),
        median=statistics.median(deltas),
        interval_kind="ci95" if len(deltas) >= MIN_PAIRS_FOR_CI95 else "range",
        low=low,
        high=high,
    )


def paired_delta(
    subject: dict[int, float], reference: dict[int, float]
) -> dict[str, object]:
    """Paired task-clock statistics of ``subject - reference`` in ms/s.

    The remediation gate is intentionally one-sided: ``material`` is true only
    when the subject is credibly and materially slower than the reference. The
    subject being materially faster does not require a fix.
    """
    interval = paired_interval(subject, reference)
    return {
        "n_pairs": interval.n_pairs,
        "median_delta_ms_per_second": interval.median,
        # The field names stay `ci95_*` for stability; `interval_kind`
        # says whether the bounds are a real interval or just a range.
        "interval_kind": interval.interval_kind,
        "ci95_low": interval.low,
        "ci95_high": interval.high,
        "material": interval.low > 0.0
        and interval.median >= MATERIAL_FLOOR_MS_PER_SECOND,
    }


def pair_order(present: set[str]) -> list[tuple[str, str]]:
    """The (subject, reference) pairs to report for a set of terminals.

    The two Freminal builds first, then each build against each peer present.
    """
    pairs: list[tuple[str, str]] = []
    if all(build in present for build in FREMINAL_BUILDS):
        pairs.append(FREMINAL_BUILDS)
    pairs.extend(
        (build, peer)
        for build in FREMINAL_BUILDS
        if build in present
        for peer in PEERS
        if peer in present
    )
    return pairs


def summarize(
    samples: list[Sample],
    expected_repeats: int,
    expected_terminals: frozenset[str] | None = None,
) -> list[dict[str, object]]:
    grouped: dict[str, dict[str, dict[int, float]]] = defaultdict(
        lambda: defaultdict(dict)
    )
    for sample in samples:
        if sample.repeat in grouped[sample.workload][sample.terminal]:
            raise ValueError(
                f"duplicate sample: {sample.workload}/{sample.terminal}/{sample.repeat}"
            )
        grouped[sample.workload][sample.terminal][sample.repeat] = (
            sample.task_clock_ms_per_second
        )

    # The set summarised is the set the samples contain; every workload must
    # then carry exactly that set.
    required = {sample.terminal for sample in samples}
    # A caller that knows which terminals the run was meant to measure says so,
    # because a capture that lost a whole terminal would otherwise be summarised
    # as a smaller set without complaint.
    if expected_terminals is not None and required != expected_terminals:
        missing = sorted(expected_terminals - required)
        unexpected = sorted(required - expected_terminals)
        raise ValueError(
            f"terminals: missing terminals: {missing}; unexpected: {unexpected}"
        )
    if not grouped:
        return []
    unknown = sorted(required - set(TERMINAL_ORDER))
    if unknown:
        raise ValueError(f"unknown terminals: {unknown}; known: {list(TERMINAL_ORDER)}")
    if len(required) < 2:
        raise ValueError(
            f"need at least two terminals to pair, got: {sorted(required)}"
        )
    if not required.intersection(FREMINAL_BUILDS):
        raise ValueError(
            f"no Freminal build among the terminals {sorted(required)}: "
            "there is no pair to report"
        )
    first = next(name for name in TERMINAL_ORDER if name in required)
    pairs = pair_order(required)

    peer_rows: list[dict[str, object]] = []
    pair_rows: list[dict[str, object]] = []
    for workload, terminals in sorted(grouped.items()):
        if set(terminals) != required:
            missing = sorted(required - set(terminals))
            unexpected = sorted(set(terminals) - required)
            raise ValueError(
                f"{workload}: missing terminals: {missing}; unexpected: {unexpected}"
            )
        # Every terminal must carry the same repeat IDs, and exactly the
        # expected number of them. Checking only the Freminal/peer
        # intersection would let a short or misaligned terminal slip through
        # whenever it happened not to be chosen as the peer.
        repeat_ids = {name: set(terminals[name]) for name in sorted(required)}
        for name, ids in repeat_ids.items():
            if len(ids) != expected_repeats:
                raise ValueError(
                    f"{workload}: {name} has {len(ids)} repeats, "
                    f"expected {expected_repeats}"
                )
        reference = repeat_ids[first]
        for name, ids in repeat_ids.items():
            if ids != reference:
                raise ValueError(
                    f"{workload}: repeat IDs differ: {first}={sorted(reference)} "
                    f"{name}={sorted(ids)}"
                )
        # The worst-peer row: Freminal against whichever peer is slower.
        if "freminal" in required and all(peer in required for peer in PEERS):
            peer = max(
                PEERS, key=lambda name: statistics.median(terminals[name].values())
            )
            peer_rows.append(
                {
                    "workload": workload,
                    "peer": peer,
                    **paired_delta(terminals["freminal"], terminals[peer]),
                }
            )
        if required != DEFAULT_TERMINALS:
            pair_rows.extend(
                {
                    "workload": workload,
                    "subject": subject,
                    "reference": reference_name,
                    **paired_delta(terminals[subject], terminals[reference_name]),
                }
                for subject, reference_name in pairs
            )
    return peer_rows + pair_rows


def format_result(result: dict[str, object]) -> str:
    """One report line: a worst-peer row, or a pair row when ``subject`` is set."""
    if "subject" in result:
        head = (
            "{workload}: {subject} vs {reference} n={n_pairs} "
            "delta={median_delta_ms_per_second:.6f} ms/s "
        )
    else:
        head = (
            "{workload}: peer={peer} n={n_pairs} "
            "delta={median_delta_ms_per_second:.6f} ms/s "
        )
    return (
        head + "{interval_kind}=[{ci95_low:.6f},{ci95_high:.6f}] material={material}"
    ).format(**result) + (
        " (screen only: confirm before claiming)"
        if result["interval_kind"] == "range" and result["material"]
        else ""
    )


PAIR_SECTION_HEADER = "paired deltas: first terminal minus second, paired by repeat"


def format_report(results: list[dict[str, object]]) -> list[str]:
    """The report lines: worst-peer rows, then the pair section if there is one."""
    peer_lines = [format_result(r) for r in results if "subject" not in r]
    pair_lines = [format_result(r) for r in results if "subject" in r]
    if pair_lines:
        return [*peer_lines, PAIR_SECTION_HEADER, *pair_lines]
    return peer_lines


PER_LINE_SECTION_HEADER = (
    "per-line paired deltas: first terminal minus second, paired by repeat "
    "(no materiality floor)"
)


def per_line_rows(samples: list[Sample]) -> list[dict[str, object]]:
    """Paired per-line deltas for every workload that counted its lines.

    A workload qualifies only when every sample of every terminal carries both
    a line count and its interval, so a pair is never half measured. Each row
    pairs one (subject, reference) from ``pair_order`` and carries the paired
    interval of CPU ms per million lines and of lines per second. Call it after
    ``summarize``, which has already validated the terminals and repeats.

    A workload with a counter whose sample counted no lines at all (a stalled
    flood) cannot be divided by; instead of its pairs it gets one ``skipped`` row
    naming the first such sample, in terminal order then repeat order, so it never
    just disappears from the section.
    """
    by_workload: dict[str, dict[str, list[Sample]]] = defaultdict(
        lambda: defaultdict(list)
    )
    for sample in samples:
        by_workload[sample.workload][sample.terminal].append(sample)
    present = {sample.terminal for sample in samples}
    rows: list[dict[str, object]] = []
    for workload, terminals in sorted(by_workload.items()):
        empty = sorted(
            (
                (TERMINAL_ORDER.index(s.terminal), s.repeat, s.terminal)
                for group in terminals.values()
                for s in group
                if s.lines is not None and s.lines == 0
            ),
        )
        if empty:
            _, repeat, terminal = empty[0]
            rows.append(
                {"workload": workload, "skipped_terminal": terminal, "skipped_repeat": repeat}
            )
            continue
        if any(
            s.cpu_ms_per_million_lines is None or s.lines_per_second is None
            for group in terminals.values()
            for s in group
        ):
            continue
        cpu = {
            name: {s.repeat: float(s.cpu_ms_per_million_lines or 0.0) for s in group}
            for name, group in terminals.items()
        }
        rate = {
            name: {s.repeat: float(s.lines_per_second or 0.0) for s in group}
            for name, group in terminals.items()
        }
        for subject, reference in pair_order(present):
            rows.append(
                {
                    "workload": workload,
                    "subject": subject,
                    "reference": reference,
                    "cpu_ms_per_million_lines": paired_interval(
                        cpu[subject], cpu[reference]
                    ),
                    "lines_per_second": paired_interval(
                        rate[subject], rate[reference]
                    ),
                }
            )
    return rows


def format_per_line_report(rows: list[dict[str, object]]) -> list[str]:
    """The per-line section: its header and one line per pair, or nothing."""
    if not rows:
        return []
    lines = [PER_LINE_SECTION_HEADER]
    for row in rows:
        if "skipped_terminal" in row:
            lines.append(
                f"{row['workload']}: per-line figures skipped: "
                f"{row['skipped_terminal']} repeat {row['skipped_repeat']} "
                "counted no lines"
            )
            continue
        cpu = row["cpu_ms_per_million_lines"]
        rate = row["lines_per_second"]
        assert isinstance(cpu, PairedInterval) and isinstance(rate, PairedInterval)
        lines.append(
            f"{row['workload']}: {row['subject']} vs {row['reference']} "
            f"n={cpu.n_pairs} "
            f"cpu_ms/Mlines delta={cpu.median:.3f} "
            f"{cpu.interval_kind}=[{cpu.low:.3f},{cpu.high:.3f}] "
            f"lines/s delta={rate.median:.1f} "
            f"{rate.interval_kind}=[{rate.low:.1f},{rate.high:.1f}]"
        )
    return lines


def median_or_none(values: list[float]) -> float | None:
    return statistics.median(values) if values else None


def grid_summary(group: list[Sample]) -> tuple[str, float | None]:
    """The grid label and median cell count across a group's repeats.

    The label is ``ROWSxCOLS`` when every repeat had the same grid, ``mixed``
    when they differ, and ``n/a`` when none recorded one.
    """
    grids = [
        (s.grid_rows, s.grid_cols)
        for s in group
        if s.grid_rows is not None and s.grid_cols is not None
    ]
    if not grids:
        return NOT_AVAILABLE, None
    cells = statistics.median(rows * cols for rows, cols in grids)
    if len(set(grids)) == 1:
        rows, cols = grids[0]
        return f"{rows}x{cols}", cells
    return "mixed", cells


def cpu_per_kilocell(group: list[Sample]) -> float | None:
    """Median across repeats of task-clock ms/s per 1,000 grid cells.

    Computed per repeat from that repeat's own grid, so a terminal whose grid
    differed between repeats (``mixed``) is still normalised correctly. Repeats
    with no recorded grid are skipped; None when none has one.
    """
    return median_or_none(
        [
            s.task_clock_ms_per_second / (s.grid_rows * s.grid_cols) * 1000.0
            for s in group
            if s.grid_rows and s.grid_cols
        ]
    )


def steady_rows(
    samples: list[Sample], frames: list[FrameCount]
) -> list[dict[str, object]]:
    """Per workload and terminal: medians across repeats, per wall-second.

    Rates that were not collected (blank cells, or no frame-pass row for the
    workload and terminal) are None. Frames are toplevel commits that followed a
    buffer attach; commits are all toplevel commits. Each row also carries the
    PTY grid the terminal delivered, because per-cell cost only compares across
    terminals that drew the same number of cells.
    """
    by_key: dict[tuple[str, str], list[Sample]] = defaultdict(list)
    for sample in samples:
        by_key[(sample.workload, sample.terminal)].append(sample)
    frames_by_key: dict[tuple[str, str], list[FrameCount]] = defaultdict(list)
    for count in frames:
        frames_by_key[(count.workload, count.terminal)].append(count)

    rows: list[dict[str, object]] = []
    for workload in sorted({sample.workload for sample in samples}):
        for terminal in TERMINAL_ORDER:
            group = by_key.get((workload, terminal))
            if not group:
                continue
            counted = frames_by_key.get((workload, terminal), [])
            grid, cells = grid_summary(group)
            rows.append(
                {
                    "workload": workload,
                    "terminal": terminal,
                    "grid": grid,
                    "cells": cells,
                    "cpu_ms_per_second": statistics.median(
                        s.task_clock_ms_per_second for s in group
                    ),
                    "cpu_ms_per_second_per_kilocell": cpu_per_kilocell(group),
                    "user_ms_per_second": median_or_none(
                        [
                            s.user_task_clock_ms / s.wall_seconds
                            for s in group
                            if s.user_task_clock_ms is not None
                        ]
                    ),
                    "system_ms_per_second": median_or_none(
                        [
                            s.kernel_task_clock_ms / s.wall_seconds
                            for s in group
                            if s.kernel_task_clock_ms is not None
                        ]
                    ),
                    "wakeups_per_second": median_or_none(
                        [
                            s.wakeups / s.wall_seconds
                            for s in group
                            if s.wakeups is not None
                        ]
                    ),
                    "lines_per_second": median_or_none(
                        [
                            s.lines_per_second
                            for s in group
                            if s.lines_per_second is not None
                        ]
                    ),
                    "cpu_ms_per_million_lines": median_or_none(
                        [
                            s.cpu_ms_per_million_lines
                            for s in group
                            if s.cpu_ms_per_million_lines is not None
                        ]
                    ),
                    "frames_per_second": median_or_none(
                        [c.toplevel_buffer_commits / c.wall_seconds for c in counted]
                    ),
                    "commits_per_second": median_or_none(
                        [c.toplevel_commits / c.wall_seconds for c in counted]
                    ),
                }
            )
    return rows


# Threads whose median CPU is below this (ms/s) are left out of the per-thread
# table; it is the table's own resolution, not a materiality threshold.
THREAD_FLOOR_MS_PER_SECOND = 0.001
THREAD_SECTION_HEADER = (
    "per-thread cpu: medians across repeats, threads grouped by name, per wall-second"
)
READER_SECTION_HEADER = (
    "reader reads: medians across repeats, read syscalls of the Freminal reader thread"
)


def per_thread_rows(
    threads: list[ThreadCpu], samples: list[Sample]
) -> list[dict[str, object]]:
    """Per workload, terminal and thread name: medians across the repeats.

    A thread name is summed over the threads that carry it in a repeat, and a name
    absent from a repeat counts as zero for it. ``ms/Mlines`` is that sum over the
    sample's line count, for the samples that have one. The thread snapshots and
    the line counter are read at the same two points, so both bracket the same
    interval and the sum is divided by the line count directly; ``cpu_ms/s``
    divides by the nominal ``wall_seconds`` like every other ms/s figure, so the
    sum over threads can exceed the process task clock slightly. A row of
    ``threads`` that no sample accounts for is an error: the two CSVs come from
    one capture.
    """
    by_sample = {(s.workload, s.terminal, s.repeat): s for s in samples}
    cpu: dict[tuple[str, str], dict[str, dict[int, list[float]]]] = defaultdict(
        lambda: defaultdict(lambda: defaultdict(list))
    )
    for thread in threads:
        if (thread.workload, thread.terminal, thread.repeat) not in by_sample:
            raise ValueError(
                f"threads row has no sample: "
                f"{thread.workload}/{thread.terminal}/{thread.repeat}"
            )
        cpu[(thread.workload, thread.terminal)][thread.comm][thread.repeat].append(
            thread.cpu_ms
        )

    rows: list[dict[str, object]] = []
    for workload in sorted({workload for workload, _ in cpu}):
        for terminal in TERMINAL_ORDER:
            comms = cpu.get((workload, terminal))
            if comms is None:
                continue
            group = [
                s for s in samples if s.workload == workload and s.terminal == terminal
            ]
            terminal_rows: list[tuple[float, str, dict[str, object]]] = []
            for comm, per_repeat in comms.items():
                totals = [sum(per_repeat.get(s.repeat, [])) for s in group]
                counts = [len(per_repeat.get(s.repeat, [])) for s in group]
                rate = statistics.median(
                    total / s.wall_seconds for total, s in zip(totals, group)
                )
                if rate < THREAD_FLOOR_MS_PER_SECOND:
                    continue
                row: dict[str, object] = {
                    "workload": workload,
                    "terminal": terminal,
                    "comm": comm,
                    "threads": statistics.median(counts),
                    "cpu_ms_per_second": rate,
                    "cpu_ms_per_million_lines": median_or_none(
                        [
                            total / s.lines * 1_000_000.0
                            for total, s in zip(totals, group)
                            if s.lines
                        ]
                    ),
                }
                terminal_rows.append((-rate, comm, row))
            # Busiest first, then by name.
            terminal_rows.sort(key=lambda entry: entry[:2])
            rows.extend(entry[2] for entry in terminal_rows)
    return rows


def format_thread_table(rows: list[dict[str, object]]) -> list[str]:
    """The per-thread section: its header and a fixed-width table, or nothing."""
    if not rows:
        return []
    workload_width = max([len("workload"), *(len(str(r["workload"])) for r in rows)])
    terminal_width = max([len("terminal"), *(len(str(r["terminal"])) for r in rows)])
    comm_width = max([len("comm"), *(len(str(r["comm"])) for r in rows)])
    lines = [
        THREAD_SECTION_HEADER,
        f"{'workload':<{workload_width}}  {'terminal':<{terminal_width}}"
        f"  {'comm':<{comm_width}}  {'threads':>7}  {'cpu_ms/s':>11}  {'ms/Mlines':>11}",
    ]
    for row in rows:
        per_line = row["cpu_ms_per_million_lines"]
        per_line_text = NOT_AVAILABLE if per_line is None else f"{per_line:.1f}"
        lines.append(
            f"{row['workload']!s:<{workload_width}}  {row['terminal']!s:<{terminal_width}}"
            f"  {row['comm']!s:<{comm_width}}  {row['threads']:>7g}"
            f"  {row['cpu_ms_per_second']:>11.3f}  {per_line_text:>11}"
        )
    return lines


def reader_rows(samples: list[Sample]) -> list[dict[str, object]]:
    """Per workload and terminal that has a reader read count: medians.

    ``reads/s`` divides by the nominal interval the perf counter ran over.
    ``bytes/read`` is the bytes read per second over the measured line interval
    divided by the reads per second over the nominal one (the bytes and the reads
    cover different windows, so each is first made a rate); it is None without
    bytes or a line interval, and for a sample with no reads.
    """
    by_key: dict[tuple[str, str], list[Sample]] = defaultdict(list)
    for sample in samples:
        if sample.reader_reads is not None:
            by_key[(sample.workload, sample.terminal)].append(sample)
    rows: list[dict[str, object]] = []
    for workload in sorted({workload for workload, _ in by_key}):
        for terminal in TERMINAL_ORDER:
            group = by_key.get((workload, terminal))
            if not group:
                continue
            rows.append(
                {
                    "workload": workload,
                    "terminal": terminal,
                    "reads_per_second": statistics.median(
                        (s.reader_reads or 0.0) / s.wall_seconds for s in group
                    ),
                    "bytes_per_read": median_or_none(
                        [
                            (s.bytes / s.lines_wall_seconds)
                            / (s.reader_reads / s.wall_seconds)
                            for s in group
                            if s.bytes is not None
                            and s.lines_wall_seconds
                            and s.reader_reads
                        ]
                    ),
                }
            )
    return rows


def format_reader_table(rows: list[dict[str, object]]) -> list[str]:
    """The reader section: its header and a fixed-width table, or nothing."""
    if not rows:
        return []
    workload_width = max([len("workload"), *(len(str(r["workload"])) for r in rows)])
    terminal_width = max([len("terminal"), *(len(str(r["terminal"])) for r in rows)])
    lines = [
        READER_SECTION_HEADER,
        f"{'workload':<{workload_width}}  {'terminal':<{terminal_width}}"
        f"  {'reads/s':>11}  {'bytes/read':>11}",
    ]
    for row in rows:
        per_read = row["bytes_per_read"]
        per_read_text = NOT_AVAILABLE if per_read is None else f"{per_read:.1f}"
        lines.append(
            f"{row['workload']!s:<{workload_width}}  {row['terminal']!s:<{terminal_width}}"
            f"  {row['reads_per_second']:>11.1f}  {per_read_text:>11}"
        )
    return lines


# Widths of the grid ("ROWSxCOLS", "mixed", "n/a") and cell-count columns.
GRID_WIDTH = 9
CELLS_WIDTH = 6

STEADY_COLUMNS = (
    ("cpu_ms_per_second", "cpu_ms/s"),
    # task-clock ms/s divided by the grid's cell count, times 1,000: the
    # per-cell cross-check beside the raw figure.
    ("cpu_ms_per_second_per_kilocell", "cpu/kcell"),
    ("user_ms_per_second", "user_ms/s"),
    ("system_ms_per_second", "system_ms/s"),
    ("wakeups_per_second", "wakeups/s"),
    ("frames_per_second", "frames/s"),
    ("commits_per_second", "commits/s"),
)


# Per-line columns, shown only when some row counted its lines. Each is
# (key, title, decimals); the table's other columns all print three.
STEADY_LINE_COLUMNS = (
    ("lines_per_second", "lines/s", 0),
    ("cpu_ms_per_million_lines", "ms/Mlines", 1),
)


def format_steady_table(rows: list[dict[str, object]]) -> list[str]:
    """Fixed-width table lines; a missing metric prints as ``n/a``.

    The per-line columns follow the others and appear only when at least one row
    has line data, so a capture without it prints the table it always did.
    """
    columns = [(key, title, 3) for key, title in STEADY_COLUMNS]
    if any(row.get(key) is not None for key, _, _ in STEADY_LINE_COLUMNS for row in rows):
        columns.extend(STEADY_LINE_COLUMNS)
    workload_width = max([len("workload"), *(len(str(r["workload"])) for r in rows)])
    # `freminal-base` is wider than the heading; the column grows only for a set
    # that contains it, so the default set's table is unchanged.
    terminal_width = max([len("terminal"), *(len(str(r["terminal"])) for r in rows)])
    header = (
        f"{'workload':<{workload_width}}  {'terminal':<{terminal_width}}"
        f"  {'grid':>{GRID_WIDTH}}"
        f"  {'cells':>{CELLS_WIDTH}}"
        + "".join(f"  {title:>11}" for _, title, _ in columns)
    )
    lines = [
        "steady table: medians across repeats, per wall-second",
        header,
    ]
    for row in rows:
        cells = []
        for key, _, decimals in columns:
            value = row.get(key)
            text = NOT_AVAILABLE if value is None else f"{value:.{decimals}f}"
            cells.append(f"  {text:>11}")
        cell_count = row["cells"]
        cell_text = NOT_AVAILABLE if cell_count is None else f"{cell_count:.0f}"
        lines.append(
            f"{row['workload']!s:<{workload_width}}  {row['terminal']!s:<{terminal_width}}"
            f"  {row['grid']!s:>{GRID_WIDTH}}  {cell_text:>{CELLS_WIDTH}}"
            + "".join(cells)
        )
    return lines


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("csv_path", type=Path)
    parser.add_argument("--expected-repeats", type=int, required=True)
    parser.add_argument(
        "--terminals",
        metavar="NAMES",
        help="space-separated terminals the run measured; the samples must "
        "contain exactly this set (default: whatever the samples contain)",
    )
    parser.add_argument(
        "--frames",
        type=Path,
        metavar="FRAMES_CSV",
        help="steady frame-pass CSV; adds the per-terminal medians table",
    )
    parser.add_argument(
        "--threads",
        type=Path,
        metavar="THREADS_CSV",
        help="per-thread CPU CSV from the same capture; adds the per-thread table",
    )
    args = parser.parse_args()
    samples = read_samples(args.csv_path)
    expected_terminals = (
        None if args.terminals is None else frozenset(args.terminals.split())
    )
    results = summarize(samples, args.expected_repeats, expected_terminals)
    for line in format_report(results):
        print(line)
    for line in format_per_line_report(per_line_rows(samples)):
        print(line)
    if args.frames is not None:
        for line in format_steady_table(
            steady_rows(samples, read_frames(args.frames))
        ):
            print(line)
    if args.threads is not None:
        for line in format_thread_table(
            per_thread_rows(read_threads(args.threads), samples)
        ):
            print(line)
    for line in format_reader_table(reader_rows(samples)):
        print(line)


if __name__ == "__main__":
    main()
