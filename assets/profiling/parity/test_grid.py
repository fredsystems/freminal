#!/usr/bin/env python3
"""Deterministic tests for the equal-PTY-grid helpers in workloads.sh.

The helpers float and resize one Hyprland window until the terminal's PTY grid
equals a target. These tests source workloads.sh in a bash subprocess and put
fake `hyprctl` and `stty` executables first on PATH: the fakes simulate one
window whose grid is a step function of its pixel size, so the real compositor
is never touched.

Run with: python3 -m unittest assets/profiling/parity/test_grid.py
(or `python3 test_grid.py` from this directory).
"""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

WORKLOADS = Path(__file__).resolve().parent / "workloads.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")
ADDRESS = "0xabc"

# A fake compositor. State lives in files under $STUB_DIR so the fake `hyprctl`
# and the fake `stty` agree about the one window. Knobs, all optional:
#   STUB_LUA=0          reject the Lua dispatch form (a pre-Lua Hyprland)
#   STUB_IGNORE_RESIZE=1  accept resize requests but never apply them
#   STUB_COL_STEP=N     columns come in multiples of N
HYPRCTL = r"""#!/usr/bin/env bash
set -u
dir=$STUB_DIR
printf '%s\n' "$*" >>"$dir/calls.log"
read -r w <"$dir/w"
read -r h <"$dir/h"
read -r floating <"$dir/floating"
read -r active <"$dir/active"
# Optional placement state, with defaults: the window's position, the id of the
# monitor it is on, its workspace, and each monitor's scale.
at="0 0"
[[ -r $dir/at ]] && read -r at <"$dir/at"
read -r ax ay <<<"$at"
monitor=0
[[ -r $dir/monitor ]] && read -r monitor <"$dir/monitor"
workspace=1
[[ -r $dir/workspace ]] && read -r workspace <"$dir/workspace"
scale0=1
[[ -r $dir/scale0 ]] && read -r scale0 <"$dir/scale0"
scale1=1
[[ -r $dir/scale1 ]] && read -r scale1 <"$dir/scale1"
case "$1" in
clients)
	printf '[{"address":"%s","floating":%s,"size":[%s,%s],"at":[%s,%s],"monitor":%s,"workspace":{"id":%s,"name":"%s"}}]\n' \
		"$STUB_ADDRESS" "$floating" "$w" "$h" "$ax" "$ay" "$monitor" "$workspace" "$workspace"
	;;
monitors)
	printf '[{"id":0,"name":"eDP-1","scale":%s},{"id":1,"name":"DP-2","scale":%s}]\n' \
		"$scale0" "$scale1"
	;;
activewindow)
	printf '{"address":"%s"}\n' "$active"
	;;
dispatch)
	expr=$2
	lua=1
	[[ $expr == hl.dsp.* ]] || lua=0
	if [[ $lua == 1 && ${STUB_LUA:-1} == 0 ]]; then
		printf 'Invalid dispatcher\n'
		exit 0
	fi
	if [[ $lua == 0 && ${STUB_LUA:-1} == 1 ]]; then
		printf 'error: 3 [string "return hl.dispatch(%s)"]:1: syntax error\n' "$expr"
		exit 7
	fi
	if [[ $expr == *window.float* || $expr == setfloating ]]; then
		printf 'true\n' >"$dir/floating"
	elif [[ $expr == *window.resize* || $expr == resizewindowpixel ]]; then
		if [[ $lua == 1 ]]; then
			[[ $expr =~ x\ =\ ([0-9]+),\ y\ =\ ([0-9]+) ]]
			nw=${BASH_REMATCH[1]} nh=${BASH_REMATCH[2]}
		else
			[[ $3 =~ exact\ ([0-9]+)\ ([0-9]+), ]]
			nw=${BASH_REMATCH[1]} nh=${BASH_REMATCH[2]}
		fi
		if [[ ${STUB_IGNORE_RESIZE:-0} != 1 ]]; then
			printf '%s\n' "$nw" >"$dir/w"
			printf '%s\n' "$nh" >"$dir/h"
		fi
	elif [[ $expr == *window.center* || $expr == centerwindow ]]; then
		printf 'centered\n' >>"$dir/centered"
	fi
	printf 'ok\n'
	;;
esac
"""

STTY = r"""#!/usr/bin/env bash
set -u
dir=$STUB_DIR
read -r w <"$dir/w"
read -r h <"$dir/h"
cols=$(((w - STUB_OVERHEAD_W) / STUB_CELL_W))
rows=$(((h - STUB_OVERHEAD_H) / STUB_CELL_H))
step=${STUB_COL_STEP:-1}
cols=$((cols / step * step))
printf '%s %s\n' "$rows" "$cols"
"""


def write_executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


class FakeHyprland:
    """A temp directory, a fake `hyprctl` and `stty` first on PATH, and a way to
    run bash against them. A mixin: the test classes below add TestCase."""

    # What the bash snippet sources before running; subclasses may change it.
    sourced = WORKLOADS

    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        root = Path(self._directory.name)
        self.state = root / "state"
        self.state.mkdir()
        self.bin = root / "bin"
        self.bin.mkdir()
        self.record = root / "equal-grid.txt"
        write_executable(self.bin / "hyprctl", HYPRCTL)
        write_executable(self.bin / "stty", STTY)
        self.set_window(1257, 1302, floating="false", active=ADDRESS)

    def place(self, **state: str) -> None:
        """Set optional placement state: at, monitor, workspace, scale0, scale1."""
        for name, value in state.items():
            (self.state / name).write_text(f"{value}\n")

    def set_window(self, w: int, h: int, floating: str, active: str) -> None:
        (self.state / "w").write_text(f"{w}\n")
        (self.state / "h").write_text(f"{h}\n")
        (self.state / "floating").write_text(f"{floating}\n")
        (self.state / "active").write_text(f"{active}\n")

    def env(self, **extra: str) -> dict[str, str]:
        environment = {
            # The fakes come first so the real hyprctl and stty are never run.
            "PATH": f"{self.bin}{os.pathsep}{os.environ.get('PATH', '')}",
            "HOME": self._directory.name,
            "STUB_DIR": str(self.state),
            "STUB_ADDRESS": ADDRESS,
            "STUB_CELL_W": "9",
            "STUB_CELL_H": "18",
            "STUB_OVERHEAD_W": "0",
            "STUB_OVERHEAD_H": "0",
            "PARITY_GRID_SETTLE_DELAY": "0",
            "PARITY_GRID_POLL_INTERVAL": "0",
        }
        environment.update(extra)
        return environment

    def run_bash(self, script: str, **extra: str) -> subprocess.CompletedProcess[str]:
        assert BASH is not None
        return subprocess.run(
            [BASH, "-c", f'source "{self.sourced}"\n{script}'],
            capture_output=True,
            text=True,
            check=False,
            env=self.env(**extra),
        )

    def equalise(self, **extra: str) -> subprocess.CompletedProcess[str]:
        return self.run_bash(
            f"PARITY_NEW_WINDOW_ADDRESS={ADDRESS}\n"
            f'parity_equalise_grid {ADDRESS} /dev/pts/fake "{self.record}"',
            **extra,
        )

    def calls(self) -> list[str]:
        path = self.state / "calls.log"
        return path.read_text().splitlines() if path.exists() else []

    def dispatches(self) -> list[str]:
        return [c for c in self.calls() if c.startswith("dispatch")]

    def record_lines(self) -> list[str]:
        return self.record.read_text().splitlines()

    def final_pixels(self) -> tuple[int, int]:
        return (
            int((self.state / "w").read_text()),
            int((self.state / "h").read_text()),
        )

@unittest.skipIf(BASH is None or JQ is None, "needs bash and jq")
class EqualiseGridTests(FakeHyprland, unittest.TestCase):
    def test_converges_to_the_default_target_for_several_cell_sizes(self) -> None:
        # (cell w, cell h, overhead w, overhead h): plain cells, a window with a
        # menu bar above the grid, and large cells.
        for cell_w, cell_h, over_w, over_h in (
            (9, 18, 0, 0),
            (8, 17, 6, 30),
            (11, 23, 4, 28),
            (7, 14, 0, 40),
        ):
            with self.subTest(cell=(cell_w, cell_h), overhead=(over_w, over_h)):
                self.set_window(1257, 1302, floating="false", active=ADDRESS)
                (self.state / "calls.log").unlink(missing_ok=True)
                result = self.equalise(
                    STUB_CELL_W=str(cell_w),
                    STUB_CELL_H=str(cell_h),
                    STUB_OVERHEAD_W=str(over_w),
                    STUB_OVERHEAD_H=str(over_h),
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                w, h = self.final_pixels()
                self.assertEqual((h - over_h) // cell_h, 31)
                self.assertEqual((w - over_w) // cell_w, 124)
                text = self.record.read_text()
                self.assertIn("mode=equalise", text)
                self.assertIn("target_grid=31x124", text)
                self.assertIn("final_grid=31x124", text)
                self.assertIn(f"final_pixels={w}x{h}", text)
                self.assertIn("attempt 0:", text)

    def test_only_this_window_is_floated_resized_and_centred_with_lua_dispatch(
        self,
    ) -> None:
        result = self.equalise()
        self.assertEqual(result.returncode, 0, result.stderr)
        dispatches = self.dispatches()
        self.assertEqual(
            dispatches[0],
            f'dispatch hl.dsp.window.float({{ action = "enable", window = "address:{ADDRESS}" }})',
        )
        resizes = [d for d in dispatches if "window.resize" in d]
        self.assertTrue(resizes)
        for resize in resizes:
            self.assertIn("relative = false", resize)
            self.assertIn(f'window = "address:{ADDRESS}"', resize)
        self.assertEqual(
            dispatches[-1],
            f'dispatch hl.dsp.window.center({{ window = "address:{ADDRESS}" }})',
        )
        self.assertIn("dispatch_syntax=lua", self.record.read_text())
        # Nothing but window dispatches and read-only queries touched Hyprland.
        for call in self.calls():
            self.assertRegex(call, r"^(clients|activewindow|dispatch hl\.dsp\.window\.)")
        self.assertEqual((self.state / "floating").read_text().strip(), "true")
        self.assertEqual(len((self.state / "centered").read_text().splitlines()), 1)

    def test_falls_back_to_the_legacy_dispatcher_syntax(self) -> None:
        result = self.equalise(STUB_LUA="0")
        self.assertEqual(result.returncode, 0, result.stderr)
        dispatches = self.dispatches()
        self.assertIn(f"dispatch setfloating address:{ADDRESS}", dispatches)
        resizes = [d for d in dispatches if d.startswith("dispatch resizewindowpixel")]
        self.assertTrue(resizes)
        w, h = self.final_pixels()
        self.assertEqual(
            resizes[-1], f"dispatch resizewindowpixel exact {w} {h},address:{ADDRESS}"
        )
        self.assertEqual(dispatches[-1], "dispatch centerwindow")
        self.assertIn("dispatch_syntax=legacy", self.record.read_text())

    def test_an_already_correct_grid_is_not_resized(self) -> None:
        self.set_window(124 * 9, 31 * 18, floating="false", active=ADDRESS)
        result = self.equalise()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse([d for d in self.dispatches() if "resize" in d])
        self.assertIn("attempts=0", self.record.read_text())
        self.assertEqual(self.final_pixels(), (124 * 9, 31 * 18))

    def test_a_custom_target_is_honoured(self) -> None:
        result = self.equalise(PARITY_TARGET_ROWS="24", PARITY_TARGET_COLS="80")
        self.assertEqual(result.returncode, 0, result.stderr)
        w, h = self.final_pixels()
        self.assertEqual((w // 9, h // 18), (80, 24))
        self.assertIn("target_grid=24x80", self.record.read_text())

    def test_an_unreachable_grid_fails_listing_every_attempt(self) -> None:
        result = self.equalise(STUB_IGNORE_RESIZE="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("could not reach grid 31x124 after 10 resize attempts", result.stderr)
        for attempt in range(11):
            self.assertIn(f"attempt {attempt}:", result.stderr)

    def test_a_grid_the_pixel_size_cannot_produce_fails_when_the_bracket_closes(
        self,
    ) -> None:
        # Columns come in multiples of two, so an odd target never occurs.
        result = self.equalise(STUB_COL_STEP="2", PARITY_TARGET_COLS="125")
        self.assertEqual(result.returncode, 1)
        self.assertIn("no pixel size gives grid 31x125", result.stderr)
        self.assertIn("attempt 0:", result.stderr)

    def test_a_window_that_is_not_active_is_never_dispatched_to(self) -> None:
        self.set_window(1257, 1302, floating="false", active="0xother")
        result = self.equalise()
        self.assertEqual(result.returncode, 1)
        self.assertIn("focus left spawned window", result.stderr)
        self.assertEqual(self.dispatches(), [])

    def test_equalisation_off_changes_nothing(self) -> None:
        result = self.equalise(PARITY_EQUAL_GRID="0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), [])
        self.assertEqual(self.record_lines(), ["mode=off"])
        self.assertEqual(self.final_pixels(), (1257, 1302))

    def test_the_mode_is_a_string_and_rejects_other_values(self) -> None:
        self.assertEqual(self.run_bash("parity_equal_grid_mode").stdout.strip(), "equalise")
        self.assertEqual(
            self.run_bash("parity_equal_grid_mode", PARITY_EQUAL_GRID="0").stdout.strip(),
            "off",
        )
        bad = self.run_bash("parity_equal_grid_mode", PARITY_EQUAL_GRID="yes")
        self.assertEqual(bad.returncode, 2)
        self.assertIn("PARITY_EQUAL_GRID must be 1 or 0", bad.stderr)

    def test_the_target_defaults_and_validates(self) -> None:
        self.assertEqual(self.run_bash("parity_target_grid").stdout.strip(), "31 124")
        bad = self.run_bash("parity_target_grid", PARITY_TARGET_ROWS="0")
        self.assertEqual(bad.returncode, 2)
        bad = self.run_bash("parity_target_grid", PARITY_TARGET_COLS="wide")
        self.assertEqual(bad.returncode, 2)

    def test_a_dispatch_neither_form_accepts_names_both_replies(self) -> None:
        # The fake rejects anything that is not a Lua dispatcher expression in
        # Lua mode, so neither of these forms is accepted.
        failing = self.run_bash(
            "parity_hypr_dispatch 'not lua (' bogusdispatcher address:0xzzz"
        )
        self.assertEqual(failing.returncode, 1)
        self.assertIn("lua form ->", failing.stderr)
        self.assertIn("legacy form (bogusdispatcher address:0xzzz) ->", failing.stderr)


RUN_MATRIX = Path(__file__).resolve().parent / "run-matrix.sh"


@unittest.skipIf(BASH is None or JQ is None, "needs bash and jq")
class SeriesGeometryTests(FakeHyprland, unittest.TestCase):
    """verify_series_geometry: what must match the terminal's first sample.

    The records are captured through the fake hyprctl, so the whole chain from
    Hyprland's client and monitor lists to the comparison is exercised.
    """

    # run-matrix.sh sources workloads.sh itself.
    sourced = RUN_MATRIX

    # The laptop run's two freminal samples: the first sample's position and
    # the position of the one the old exact check rejected.
    FIRST = {"at": "326 241"}
    SECOND = {"at": "325 236"}

    def sample(self, name: str, size: tuple[int, int], **placement: str) -> str:
        """Bash that captures one sample into run dir NAME and verifies it."""
        width, height = size
        sets = "".join(
            f'printf "%s\\n" "{value}" >"$STUB_DIR/{key}"\n'
            for key, value in placement.items()
        )
        return (
            f'printf "%s\\n" {width} >"$STUB_DIR/w"\n'
            f'printf "%s\\n" {height} >"$STUB_DIR/h"\n'
            f"{sets}"
            f'mkdir -p "{self._directory.name}/{name}"\n'
            f'parity_capture_geometry {ADDRESS} "{self._directory.name}/{name}"\n'
            f'verify_series_geometry "{self._directory.name}/{name}" freminal\n'
        )

    def verify(self, script: str, **extra: str) -> subprocess.CompletedProcess[str]:
        return self.run_bash(
            f'GEOMETRY_BASELINE_FILE="{self._directory.name}/geometry.tsv"\n'
            f"{script}",
            **extra,
        )

    def first_sample(self) -> str:
        return self.sample(
            "first", (1269, 676), monitor="0", workspace="6", scale0="1.5", **self.FIRST
        )

    def test_the_geometry_record_names_monitor_scale_workspace_position_and_size(
        self,
    ) -> None:
        result = self.verify(self.first_sample())
        self.assertEqual(result.returncode, 0, result.stderr)
        record = (Path(self._directory.name) / "first" / "hyprland-geometry.tsv").read_text()
        self.assertEqual(record, "eDP-1\t1.5\t6\t326\t241\t1269\t676\n")

    def test_equalise_mode_accepts_a_different_position_and_size_and_notes_it(
        self,
    ) -> None:
        # The laptop's records: 326,241 1269x676 first, then 325,236 1270x687.
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1270, 687), monitor="0", workspace="6", scale0="1.5", **self.SECOND)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        notes = [line for line in result.stdout.splitlines() if line.startswith("note:")]
        self.assertEqual(len(notes), 1, result.stdout)
        self.assertIn("freminal window differs from its first sample", notes[0])
        self.assertIn("at 326,241 size 1269x676, now at 325,236 size 1270x687", notes[0])
        # The second sample's own record is kept either way.
        record = (Path(self._directory.name) / "second" / "hyprland-geometry.tsv").read_text()
        self.assertEqual(record, "eDP-1\t1.5\t6\t325\t236\t1270\t687\n")

    def test_equalise_mode_identical_records_print_no_note(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1269, 676), monitor="0", workspace="6", scale0="1.5", **self.FIRST)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("note:", result.stdout)

    def test_equalise_mode_rejects_a_different_monitor(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1270, 687), monitor="1", workspace="6", scale0="1.5", **self.SECOND)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("monitor of freminal differs from its first sample (eDP-1, now DP-2)", result.stderr)

    def test_equalise_mode_rejects_a_different_scale(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1270, 687), monitor="0", workspace="6", scale0="1.25", **self.SECOND)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("monitor scale of freminal differs from its first sample (1.5, now 1.25)", result.stderr)

    def test_equalise_mode_rejects_a_different_workspace(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1270, 687), monitor="0", workspace="7", scale0="1.5", **self.SECOND)
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("workspace of freminal differs from its first sample (6, now 7)", result.stderr)

    def test_off_mode_rejects_a_one_pixel_difference(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1270, 676), monitor="0", workspace="6", scale0="1.5", **self.FIRST),
            PARITY_EQUAL_GRID="0",
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("geometry of freminal differs from its first sample", result.stderr)
        self.assertIn("expected: eDP-1\t1.5\t6\t326\t241\t1269\t676", result.stderr)
        self.assertIn("actual:   eDP-1\t1.5\t6\t326\t241\t1270\t676", result.stderr)

    def test_off_mode_accepts_identical_records(self) -> None:
        result = self.verify(
            self.first_sample()
            + self.sample("second", (1269, 676), monitor="0", workspace="6", scale0="1.5", **self.FIRST),
            PARITY_EQUAL_GRID="0",
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_each_terminal_is_compared_with_its_own_first_sample(self) -> None:
        # A different terminal may have a different size without any note.
        second = self.sample("second", (1000, 600), monitor="0", workspace="6", scale0="1.5", **self.FIRST).replace(
            "freminal", "ghostty"
        )
        result = self.verify(self.first_sample() + second)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("note:", result.stdout)

    def test_the_record_fails_when_the_window_monitor_is_unknown(self) -> None:
        result = self.verify(
            self.sample("first", (1269, 676), monitor="9", workspace="6")
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("matches the window's monitor", result.stderr)

    def test_the_comparison_is_pure_over_two_records_and_the_mode(self) -> None:
        a = "eDP-1\\t1.5\\t6\\t326\\t241\\t1269\\t676"
        b = "eDP-1\\t1.5\\t6\\t325\\t236\\t1270\\t687"
        for mode, expected in (("equalise", 0), ("off", 1)):
            with self.subTest(mode=mode):
                result = self.run_bash(
                    f"parity_geometry_compare {mode} \"$(printf '{a}')\" \"$(printf '{b}')\" freminal"
                )
                self.assertEqual(result.returncode, expected, result.stderr)


@unittest.skipIf(BASH is None, "needs bash")
class NextPixelTests(unittest.TestCase):
    def next_px(self, target: int, *observations: str) -> subprocess.CompletedProcess[str]:
        assert BASH is not None
        arguments = " ".join(f"'{o}'" for o in (str(target), *observations))
        return subprocess.run(
            [BASH, "-c", f'source "{WORKLOADS}"\nparity_grid_next_px {arguments}'],
            capture_output=True,
            text=True,
            check=False,
        )

    def value(self, target: int, *observations: str) -> int:
        result = self.next_px(target, *observations)
        self.assertEqual(result.returncode, 0, result.stderr)
        return int(result.stdout)

    def test_an_observation_that_hits_the_target_is_the_answer(self) -> None:
        self.assertEqual(self.value(124, "1000:100", "1116:124", "1500:166"), 1116)

    def test_the_first_estimate_is_proportional(self) -> None:
        # 1000 px for 100 columns: 124 columns is 1240 px.
        self.assertEqual(self.value(124, "1000:100"), 1240)
        # Too many columns scales down the same way.
        self.assertEqual(self.value(100, "1240:124"), 1000)

    def test_the_estimate_rounds_to_the_nearest_pixel(self) -> None:
        # 1257 * 124 / 123 = 1267.2
        self.assertEqual(self.value(124, "1257:123"), 1267)

    def test_an_estimate_that_would_not_move_still_steps_one_pixel(self) -> None:
        # 5 * 124 / 123 rounds back to 5; the answer must still differ.
        self.assertEqual(self.value(124, "5:123"), 6)
        self.assertEqual(self.value(124, "5:125"), 4)

    def test_a_window_too_small_for_one_cell_doubles(self) -> None:
        self.assertEqual(self.value(124, "40:0"), 80)

    def test_a_closed_bracket_around_the_target_bisects(self) -> None:
        self.assertEqual(self.value(124, "1000:110", "1300:140"), 1150)
        self.assertEqual(self.value(124, "1000:110", "1300:140", "1150:132"), 1075)

    def test_an_estimate_is_clamped_to_the_known_bound(self) -> None:
        # Only a lower bound (1000 px gives too few columns) is known and the
        # latest observation extrapolates to 998, below it: step past the bound.
        self.assertEqual(self.value(124, "1000:123", "990:123"), 1001)
        # Only an upper bound (1000 px gives too many) is known and the latest
        # observation extrapolates to 1063, above it: stay below the bound.
        self.assertEqual(self.value(124, "1000:130", "1200:140"), 999)

    def test_a_bracket_with_no_pixel_between_fails(self) -> None:
        result = self.next_px(125, "1116:124", "1117:126")
        self.assertEqual(result.returncode, 1)

    def test_no_observations_is_an_error(self) -> None:
        self.assertEqual(self.next_px(10).returncode, 2)


if __name__ == "__main__":
    unittest.main()
