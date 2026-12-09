#!/usr/bin/env python3
"""Per-frame GUI-thread timings from a frame-profiling Freminal build.

A Freminal built with `--features frame-profiling` writes one `tracing` line per
frame under the target `freminal::frame_times`. This reads those lines from a
byte range of the process's stdout log (the measured interval, so warm-up and
teardown are excluded), and reports, per workload, the distribution of every
phase and of the whole frame, how often a frame went over a budget, and the
slowest frames with the phase that dominated each.

    frame_times.py report --manifest FILE --csv-dir DIR [--budget-ms N ...]

The manifest is a CSV written by run-matrix.sh's `frametimes` command, one row
per measured interval:

    repeat,workload,log,start_bytes,end_bytes,wall_seconds

`report` writes one per-frame CSV per interval under --csv-dir and prints the
summary. The phases are:

    snapshot   acquiring the panes' snapshots
    shaping    shaping the visible lines (zero on frames that did not rebuild)
    vertex     building background/foreground/decoration instances
    egui_pass  the whole egui pass, which includes App::update and so the three above
    tessellate egui tessellation
    gl_submit  painting the primitives, which includes the terminal paint callback
    callback   the terminal paint callback alone (nested inside gl_submit)
    swap       the buffer swap
    total      the whole frame handler

The disjoint split used to name the dominant phase is: snapshot, shaping,
vertex, egui_other (egui_pass minus those three), tessellate, gl_submit, swap and
residual (total minus egui_pass, tessellate, gl_submit and swap). `callback` is
not in that split because it is part of gl_submit.
"""

from __future__ import annotations

import argparse
import csv
import re
import statistics
import sys
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path

TARGET = "freminal::frame_times"
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
FIELD = re.compile(r"(\w+)=(\S+)")

# Frame budgets in milliseconds: the ceiling a frame must stay under, and the
# tighter target the measurement aims for.
FRAME_BUDGET_MS = 6.94
TARGET_BUDGET_MS = 4.0
# A single phase above this is flagged on its own.
PHASE_FLAG_MS = 1.0

# Measured phases in report order; (name, field in the log line).
PHASES: tuple[tuple[str, str], ...] = (
    ("snapshot", "snapshot_us"),
    ("shaping", "shaping_us"),
    ("vertex", "vertex_us"),
    ("egui_pass", "egui_pass_us"),
    ("tessellate", "tessellate_us"),
    ("gl_submit", "gl_submit_us"),
    ("callback", "callback_us"),
    ("swap", "swap_us"),
    ("total", "total_us"),
)
# Every integer field a line must carry.
REQUIRED_US = tuple(field for _, field in PHASES)
CSV_COLUMNS = ("frame", "window_id", "present", *REQUIRED_US)
# The disjoint split that names a frame's dominant phase.
DOMINANT_PHASES = (
    "snapshot",
    "shaping",
    "vertex",
    "egui_other",
    "tessellate",
    "gl_submit",
    "swap",
    "residual",
)


@dataclass(frozen=True)
class Frame:
    """One frame's line: microseconds per phase, as the log gave them."""

    frame: int
    window_id: str
    present: str
    us: dict[str, int]

    def value(self, phase: str) -> int:
        """The microseconds of a phase named as in PHASES."""
        return self.us[dict(PHASES)[phase]]

    def split(self) -> dict[str, int]:
        """The disjoint split of the frame in microseconds (see the module doc)."""
        us = self.us
        egui_other = us["egui_pass_us"] - us["snapshot_us"] - us["shaping_us"] - us["vertex_us"]
        residual = us["total_us"] - us["egui_pass_us"] - us["tessellate_us"] - us["gl_submit_us"] - us["swap_us"]
        return {
            "snapshot": us["snapshot_us"],
            "shaping": us["shaping_us"],
            "vertex": us["vertex_us"],
            "egui_other": egui_other,
            "tessellate": us["tessellate_us"],
            "gl_submit": us["gl_submit_us"],
            "swap": us["swap_us"],
            "residual": residual,
        }

    def dominant(self) -> str:
        """The name of the largest part of the disjoint split (ties go to the earlier name)."""
        split = self.split()
        return max(DOMINANT_PHASES, key=lambda name: split[name])


def parse_line(line: str) -> Frame | None:
    """The frame a log line describes, or None when it is not a complete frame-times line."""
    text = ANSI.sub("", line)
    if TARGET not in text:
        return None
    fields = dict(FIELD.findall(text))
    try:
        us = {name: int(fields[name]) for name in REQUIRED_US}
        frame = int(fields["frame"])
        window_id = fields["window_id"]
        # `tracing` writes a string field Debug-formatted, so it arrives quoted.
        present = fields["present"].strip('"')
    except (KeyError, ValueError):
        return None
    return Frame(frame=frame, window_id=window_id, present=present, us=us)


def read_interval(path: Path, start: int, end: int) -> list[Frame]:
    """The frames logged in bytes [start, end) of PATH.

    The range is cut at arbitrary byte offsets, so a line cut at either end is
    dropped: the first line unless the range begins at a line start, the last
    unless it ends with a newline.
    """
    with path.open("rb") as handle:
        handle.seek(max(start - 1, 0))
        data = handle.read(end - max(start - 1, 0))
    if start > 0:
        starts_at_line = data[:1] == b"\n"
        data = data[1:]
        if not starts_at_line:
            _, _, data = data.partition(b"\n")
    if data and not data.endswith(b"\n"):
        data = data.rpartition(b"\n")[0]
    frames = []
    for raw in data.decode("utf-8", errors="replace").splitlines():
        frame = parse_line(raw)
        if frame is not None:
            frames.append(frame)
    return frames


def percentile(sorted_values: Sequence[float], q: float) -> float:
    """The nearest-rank q-th percentile (0 < q <= 100) of an ascending sequence."""
    if not sorted_values:
        raise ValueError("percentile of no values")
    rank = max(1, -(-len(sorted_values) * q // 100))
    return sorted_values[int(rank) - 1]


@dataclass(frozen=True)
class PhaseStats:
    """Median, p90, p99 and max of one phase, in milliseconds."""

    median: float
    p90: float
    p99: float
    maximum: float
    over_flag: int


@dataclass(frozen=True)
class Summary:
    """Everything the report says about one measured interval."""

    frames: int
    wall_seconds: float
    fps: float
    phases: dict[str, PhaseStats]
    over_budget: int
    over_target: int
    presented: dict[str, int]
    slowest: list[Frame]


def summarize(
    frames: Sequence[Frame],
    wall_seconds: float,
    budget_ms: float = FRAME_BUDGET_MS,
    target_ms: float = TARGET_BUDGET_MS,
    flag_ms: float = PHASE_FLAG_MS,
    top: int = 5,
) -> Summary | None:
    """The summary of one interval, or None when it logged no frame."""
    if not frames:
        return None
    phases: dict[str, PhaseStats] = {}
    for name, field in PHASES:
        values = sorted(frame.us[field] / 1000.0 for frame in frames)
        phases[name] = PhaseStats(
            median=statistics.median(values),
            p90=percentile(values, 90),
            p99=percentile(values, 99),
            maximum=values[-1],
            over_flag=sum(1 for v in values if v > flag_ms),
        )
    totals = [frame.us["total_us"] / 1000.0 for frame in frames]
    presented: dict[str, int] = {}
    for frame in frames:
        presented[frame.present] = presented.get(frame.present, 0) + 1
    slowest = sorted(frames, key=lambda f: f.us["total_us"], reverse=True)[:top]
    return Summary(
        frames=len(frames),
        wall_seconds=wall_seconds,
        fps=len(frames) / wall_seconds if wall_seconds > 0 else 0.0,
        phases=phases,
        over_budget=sum(1 for t in totals if t > budget_ms),
        over_target=sum(1 for t in totals if t > target_ms),
        presented=presented,
        slowest=list(slowest),
    )


def render_summary(label: str, summary: Summary | None, budget_ms: float, target_ms: float, flag_ms: float) -> str:
    """The text block for one interval."""
    lines = [f"== {label} =="]
    if summary is None:
        lines.append("no frame-times lines in the measured interval (is this a frame-profiling build?)")
        return "\n".join(lines)
    presented = ", ".join(f"{kind}={count}" for kind, count in sorted(summary.presented.items()))
    lines.append(
        f"frames={summary.frames} wall={summary.wall_seconds:.1f}s frames/s={summary.fps:.1f} presented: {presented}"
    )
    lines.append(
        f"frames over {budget_ms:.2f} ms: {summary.over_budget}   over {target_ms:.2f} ms: {summary.over_target}"
    )
    lines.append(f"{'phase (ms)':<12}{'median':>9}{'p90':>9}{'p99':>9}{'max':>9}{f'n>{flag_ms:g}ms':>9}")
    for name, _ in PHASES:
        stats = summary.phases[name]
        lines.append(
            f"{name:<12}{stats.median:>9.3f}{stats.p90:>9.3f}{stats.p99:>9.3f}{stats.maximum:>9.3f}{stats.over_flag:>9d}"
        )
    flagged = [name for name, _ in PHASES if name != "total" and summary.phases[name].over_flag > 0]
    lines.append(
        "phases that exceeded "
        f"{flag_ms:g} ms in a single frame: " + (", ".join(f"{n} x{summary.phases[n].over_flag}" for n in flagged) or "none")
    )
    lines.append("slowest frames (ms; dominant phase of the disjoint split):")
    for frame in summary.slowest:
        split = frame.split()
        dominant = frame.dominant()
        lines.append(
            f"  frame {frame.frame} present={frame.present} total={frame.us['total_us'] / 1000.0:.3f} "
            f"dominant={dominant} {split[dominant] / 1000.0:.3f}"
        )
    return "\n".join(lines)


def write_frames_csv(path: Path, frames: Iterable[Frame]) -> int:
    """Write one row per frame; return the number written."""
    count = 0
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(CSV_COLUMNS)
        for frame in frames:
            writer.writerow([frame.frame, frame.window_id, frame.present, *(frame.us[f] for f in REQUIRED_US)])
            count += 1
    return count


MANIFEST_COLUMNS = ("repeat", "workload", "log", "start_bytes", "end_bytes", "wall_seconds")


@dataclass(frozen=True)
class Interval:
    """One measured interval from the manifest."""

    repeat: str
    workload: str
    log: Path
    start: int
    end: int
    wall_seconds: float

    @property
    def label(self) -> str:
        return f"{self.workload} (repeat {self.repeat})"

    @property
    def csv_name(self) -> str:
        return f"{self.workload}-repeat-{self.repeat}.csv"


def read_manifest(path: Path) -> list[Interval]:
    """The intervals of a manifest, in file order."""
    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.DictReader(handle)
        if tuple(reader.fieldnames or ()) != MANIFEST_COLUMNS:
            raise ValueError(f"{path}: expected columns {','.join(MANIFEST_COLUMNS)}, got {reader.fieldnames}")
        intervals = []
        for row in reader:
            intervals.append(
                Interval(
                    repeat=row["repeat"],
                    workload=row["workload"],
                    log=Path(row["log"]),
                    start=int(row["start_bytes"]),
                    end=int(row["end_bytes"]),
                    wall_seconds=float(row["wall_seconds"]),
                )
            )
    return intervals


def report(
    manifest: Path,
    csv_dir: Path,
    budget_ms: float = FRAME_BUDGET_MS,
    target_ms: float = TARGET_BUDGET_MS,
    flag_ms: float = PHASE_FLAG_MS,
) -> tuple[str, int]:
    """Write the per-frame CSVs and return (summary text, number of empty intervals)."""
    csv_dir.mkdir(parents=True, exist_ok=True)
    blocks = [
        f"frame budget {budget_ms:.2f} ms, target {target_ms:.2f} ms, single-phase flag {flag_ms:g} ms",
        "phases overlap: egui_pass contains snapshot, shaping and vertex; gl_submit contains callback.",
        (
            "Statistics cover every frame the handler ran, including frames that presented nothing "
            "(present=none); the presented counts are on each interval's first line."
        ),
    ]
    empty = 0
    csv_lines = []
    for interval in read_manifest(manifest):
        frames = read_interval(interval.log, interval.start, interval.end)
        target = csv_dir / interval.csv_name
        rows = write_frames_csv(target, frames)
        csv_lines.append(f"{target} ({rows} frames)")
        summary = summarize(frames, interval.wall_seconds, budget_ms, target_ms, flag_ms)
        if summary is None:
            empty += 1
        blocks.append(render_summary(interval.label, summary, budget_ms, target_ms, flag_ms))
    blocks.append("per-frame CSVs:\n" + "\n".join(csv_lines))
    return "\n\n".join(blocks) + "\n", empty


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    rep = sub.add_parser("report", help="summarise every interval of a manifest")
    rep.add_argument("--manifest", type=Path, required=True)
    rep.add_argument("--csv-dir", type=Path, required=True)
    rep.add_argument("--budget-ms", type=float, default=FRAME_BUDGET_MS)
    rep.add_argument("--target-ms", type=float, default=TARGET_BUDGET_MS)
    rep.add_argument("--flag-ms", type=float, default=PHASE_FLAG_MS)
    args = parser.parse_args(argv)
    text, empty = report(args.manifest, args.csv_dir, args.budget_ms, args.target_ms, args.flag_ms)
    sys.stdout.write(text)
    # An interval with no frames means the build had no instrumentation or the
    # log was cut wrongly; the capture must not look like a clean result.
    return 1 if empty else 0


if __name__ == "__main__":
    sys.exit(main())
