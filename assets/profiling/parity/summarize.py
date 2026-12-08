#!/usr/bin/env python3
"""Summarize paired terminal parity measurements deterministically.

The default output is the paired task-clock delta per workload. With
``--frames`` it is followed by a per-workload, per-terminal table of medians for
the steady-workload pass: CPU, user/system split, wakeups, and the frame and
commit rates counted from a Wayland protocol log.
"""

from __future__ import annotations

import argparse
import csv
import random
import statistics
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

BOOTSTRAP_SEED = 125
BOOTSTRAP_RESAMPLES = 10_000
MATERIAL_FLOOR_MS_PER_SECOND = 0.5
# A bootstrap percentile interval over fewer paired samples than this is only
# the spread of the resampled values, not a meaningful 95% confidence interval.
# Screening (3 repeats) therefore reports a "range"; confirmation (7) a "ci95".
MIN_PAIRS_FOR_CI95 = 5
TERMINAL_ORDER = ("freminal", "wezterm", "ghostty")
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

    @property
    def task_clock_ms_per_second(self) -> float:
        return self.task_clock_ms / self.wall_seconds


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

    The capture CSV also carries cycles, wakeups, GPU time, grid size,
    ``gpu_status`` and ``exited_tids``; ``DictReader`` ignores every column not
    named below, so adding capture columns never breaks the summary.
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
            )
            for row in rows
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


def summarize(samples: list[Sample], expected_repeats: int) -> list[dict[str, object]]:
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

    results: list[dict[str, object]] = []
    for workload, terminals in sorted(grouped.items()):
        required = {"freminal", "wezterm", "ghostty"}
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
        reference = repeat_ids["freminal"]
        for name, ids in repeat_ids.items():
            if ids != reference:
                raise ValueError(
                    f"{workload}: repeat IDs differ: freminal={sorted(reference)} "
                    f"{name}={sorted(ids)}"
                )
        peer = max(
            ("wezterm", "ghostty"),
            key=lambda name: statistics.median(terminals[name].values()),
        )
        repeats = sorted(reference)
        deltas = [
            terminals["freminal"][repeat] - terminals[peer][repeat]
            for repeat in repeats
        ]
        median_delta = statistics.median(deltas)
        low, high = bootstrap_median_interval(deltas)
        results.append(
            {
                "workload": workload,
                "peer": peer,
                "n_pairs": len(deltas),
                "median_delta_ms_per_second": median_delta,
                # The field names stay `ci95_*` for stability; `interval_kind`
                # says whether the bounds are a real interval or just a range.
                "interval_kind": "ci95"
                if len(deltas) >= MIN_PAIRS_FOR_CI95
                else "range",
                "ci95_low": low,
                "ci95_high": high,
                # This remediation gate is intentionally one-sided: Freminal
                # being materially faster does not require a fix.
                "material": low > 0.0 and median_delta >= MATERIAL_FLOOR_MS_PER_SECOND,
            }
        )
    return results


def format_result(result: dict[str, object]) -> str:
    return (
        "{workload}: peer={peer} n={n_pairs} delta={median_delta_ms_per_second:.6f} "
        "ms/s {interval_kind}=[{ci95_low:.6f},{ci95_high:.6f}] "
        "material={material}".format(**result)
        + (
            " (screen only: confirm before claiming)"
            if result["interval_kind"] == "range" and result["material"]
            else ""
        )
    )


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
                    "frames_per_second": median_or_none(
                        [c.toplevel_buffer_commits / c.wall_seconds for c in counted]
                    ),
                    "commits_per_second": median_or_none(
                        [c.toplevel_commits / c.wall_seconds for c in counted]
                    ),
                }
            )
    return rows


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


def format_steady_table(rows: list[dict[str, object]]) -> list[str]:
    """Fixed-width table lines; a missing metric prints as ``n/a``."""
    workload_width = max([len("workload"), *(len(str(r["workload"])) for r in rows)])
    header = (
        f"{'workload':<{workload_width}}  {'terminal':<8}  {'grid':>{GRID_WIDTH}}"
        f"  {'cells':>{CELLS_WIDTH}}"
        + "".join(f"  {title:>11}" for _, title in STEADY_COLUMNS)
    )
    lines = [
        "steady table: medians across repeats, per wall-second",
        header,
    ]
    for row in rows:
        cells = []
        for key, _ in STEADY_COLUMNS:
            value = row[key]
            text = NOT_AVAILABLE if value is None else f"{value:.3f}"
            cells.append(f"  {text:>11}")
        cell_count = row["cells"]
        cell_text = NOT_AVAILABLE if cell_count is None else f"{cell_count:.0f}"
        lines.append(
            f"{row['workload']!s:<{workload_width}}  {row['terminal']!s:<8}"
            f"  {row['grid']!s:>{GRID_WIDTH}}  {cell_text:>{CELLS_WIDTH}}"
            + "".join(cells)
        )
    return lines


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("csv_path", type=Path)
    parser.add_argument("--expected-repeats", type=int, required=True)
    parser.add_argument(
        "--frames",
        type=Path,
        metavar="FRAMES_CSV",
        help="steady frame-pass CSV; adds the per-terminal medians table",
    )
    args = parser.parse_args()
    samples = read_samples(args.csv_path)
    for result in summarize(samples, args.expected_repeats):
        print(format_result(result))
    if args.frames is not None:
        for line in format_steady_table(
            steady_rows(samples, read_frames(args.frames))
        ):
            print(line)


if __name__ == "__main__":
    main()
