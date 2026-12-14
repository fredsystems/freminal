#!/usr/bin/env python3
"""Tests for PARITY_TERMINALS, the subset selector of the multi-terminal commands.

run-matrix.sh is sourced into a bash subprocess; every step that would open a
window, run perf or need sudo is replaced by a function that logs its arguments.
Nothing real is touched.

Run with: python3 -m unittest assets/profiling/parity/test_terminals.py
(or `python3 test_terminals.py` from this directory).
"""

from __future__ import annotations

import hashlib
import os
import shutil
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from test_unattended import FakeSession, run_bash, write_executable  # noqa: E402

PARITY = Path(__file__).resolve().parent
RUN_MATRIX = PARITY / "run-matrix.sh"
BASH = shutil.which("bash")
JQ = shutil.which("jq")

# The set measured when PARITY_TERMINALS is unset, and every name it may hold.
CANONICAL = "freminal wezterm ghostty"
KNOWN = "freminal freminal-base wezterm ghostty"

# Replaces every pass step with a logger, so the orchestration can be observed.
PASS_STUBS = """
run_series_capture() {{ printf '%s\\n' "$*" >>'{root}/capture.log'; }}
run_steady_frames() {{ printf '%s\\n' "$*" >>'{root}/frames.log'; }}
python3() {{ printf '%s\\n' "$*" >>'{root}/python.log'; printf 'summary text\\n'; }}
"""

# Replaces every window-opening step of a capture pass, keeping the loops real.
CAPTURE_STUBS = """
ASSUME_READY=true
collector_preflight() {{ :; }}
record_metadata() {{ :; }}
collector_overhead_control() {{ :; }}
parity_workload_preflight() {{ :; }}
capture_one() {{ printf '%s %s\\n' "$2" "$4" >>'{root}/launches'; }}
"""


class TerminalsTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.session = FakeSession(self.root / "session")
        self.work = self.root / "work"
        self.work.mkdir()

    def run_script(self, body: str, **env: str):
        environment = self.session.env()
        # A caller's shell must not decide which terminals or base build a test sees.
        for name in ("PARITY_TERMINALS", "FREMINAL_BASE_BIN", "FREMINAL_BASE_CONFIG"):
            environment.pop(name, None)
        environment.update(env)
        script = f"source '{RUN_MATRIX}'\n{textwrap.dedent(body)}"
        return run_bash(script, environment, cwd=self.work)

    def log(self, name: str) -> list[str]:
        path = self.root / name
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def base_bin(self) -> Path:
        """An executable stand-in for the second Freminal build."""
        path = self.root / "tools" / "freminal-base"
        path.parent.mkdir(exist_ok=True)
        write_executable(path, f"#!{BASH}\n:\n")
        return path


@unittest.skipUnless(BASH, "needs bash")
class ResolveTests(TerminalsTestCase):
    def resolved(self, **env: str) -> str:
        result = self.run_script('parity_resolve_terminals; printf "%s" "${EFFECTIVE_TERMINALS[*]}"', **env)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def test_the_default_is_all_three_in_canonical_order(self) -> None:
        self.assertEqual(self.resolved(), CANONICAL)

    def test_the_set_is_all_three_before_anything_resolves_it(self) -> None:
        result = self.run_script('printf "%s" "${EFFECTIVE_TERMINALS[*]}"')
        self.assertEqual(result.stdout, CANONICAL)

    def test_a_subset_is_taken_in_canonical_order(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty freminal"), "freminal ghostty")
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty wezterm"), "wezterm ghostty")
        self.assertEqual(self.resolved(PARITY_TERMINALS="wezterm"), "wezterm")

    def test_the_full_set_in_any_order_is_the_canonical_order(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="ghostty wezterm freminal"), CANONICAL)

    def test_extra_whitespace_is_tolerated(self) -> None:
        self.assertEqual(self.resolved(PARITY_TERMINALS="  ghostty \t  freminal  "), "freminal ghostty")

    def test_an_unknown_terminal_is_rejected_with_status_two(self) -> None:
        result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS="freminal kitty")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown terminal in PARITY_TERMINALS: kitty", result.stderr)
        self.assertIn(f"known: {KNOWN}", result.stderr)

    def test_a_name_that_only_contains_a_known_one_is_rejected(self) -> None:
        for value in ("freminal2", "wez", "Freminal", "freminal,wezterm", "freminal-base2", "freminal_base"):
            with self.subTest(value=value):
                result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS=value)
                self.assertEqual(result.returncode, 2)
                self.assertIn("unknown terminal", result.stderr)

    def test_an_empty_value_is_rejected(self) -> None:
        for value in ("", "   "):
            with self.subTest(value=value):
                result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS=value)
                self.assertEqual(result.returncode, 2)
                self.assertIn("PARITY_TERMINALS is empty", result.stderr)

    def test_a_repeated_terminal_is_rejected(self) -> None:
        result = self.run_script("parity_resolve_terminals", PARITY_TERMINALS="freminal ghostty freminal")
        self.assertEqual(result.returncode, 2)
        self.assertIn("terminal given twice in PARITY_TERMINALS: freminal", result.stderr)

    def test_a_rejected_value_leaves_the_default_set(self) -> None:
        result = self.run_script(
            'parity_resolve_terminals 2>/dev/null || true; printf "%s" "${EFFECTIVE_TERMINALS[*]}"',
            PARITY_TERMINALS="freminal kitty",
        )
        self.assertEqual(result.stdout, CANONICAL)

    def summarisable(self, value: str | None) -> str:
        env = {} if value is None else {"PARITY_TERMINALS": value}
        result = self.run_script(
            "parity_resolve_terminals; parity_can_summarise && echo yes || echo no",
            FREMINAL_BASE_BIN=str(self.base_bin()),
            **env,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.strip()

    def test_two_or_more_terminals_with_a_freminal_build_can_be_summarised(self) -> None:
        for value in (None, "freminal wezterm", "freminal ghostty", "freminal freminal-base",
                      "freminal-base wezterm", "freminal-base ghostty", KNOWN):  # fmt: skip
            with self.subTest(value=value):
                self.assertEqual(self.summarisable(value), "yes")

    def test_one_terminal_or_peers_alone_have_nothing_to_pair(self) -> None:
        for value in ("freminal", "freminal-base", "wezterm", "ghostty", "wezterm ghostty"):
            with self.subTest(value=value):
                self.assertEqual(self.summarisable(value), "no")

    def test_the_second_build_is_selected_only_when_named(self) -> None:
        selected = 'parity_terminal_selected freminal-base && echo yes || echo no'
        before = self.run_script(selected)
        self.assertEqual(before.stdout.strip(), "no")
        default = self.run_script(f"parity_resolve_terminals; {selected}", FREMINAL_BASE_BIN=str(self.base_bin()))
        self.assertEqual(default.stdout.strip(), "no")
        named = self.run_script(
            f"parity_resolve_terminals; {selected}",
            FREMINAL_BASE_BIN=str(self.base_bin()),
            PARITY_TERMINALS="freminal-base",
        )
        self.assertEqual(named.stdout.strip(), "yes")


@unittest.skipUnless(BASH, "needs bash")
class FreminalBaseSelectionTests(TerminalsTestCase):
    """freminal-base is a known terminal that is never in the default set and
    that, once selected, must come with a usable binary and fixture."""

    def resolve(self, **env: str):
        return self.run_script('parity_resolve_terminals; printf "%s" "${EFFECTIVE_TERMINALS[*]}"', **env)

    def test_it_is_valid_and_sits_after_freminal_in_the_canonical_order(self) -> None:
        base = str(self.base_bin())
        for value, expected in (
            ("freminal-base", "freminal-base"),
            ("freminal-base freminal", "freminal freminal-base"),
            ("ghostty freminal-base wezterm freminal", KNOWN),
            ("wezterm freminal-base", "freminal-base wezterm"),
        ):
            with self.subTest(value=value):
                result = self.resolve(PARITY_TERMINALS=value, FREMINAL_BASE_BIN=base)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, expected)

    def test_the_default_set_does_not_change_and_needs_no_base(self) -> None:
        for env in ({}, {"FREMINAL_BASE_BIN": "/nonexistent/freminal-base"}):
            with self.subTest(env=env):
                result = self.resolve(**env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, CANONICAL)

    def test_a_set_without_the_base_ignores_a_broken_base_binary(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal wezterm", FREMINAL_BASE_BIN="/nonexistent/freminal-base")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_missing_base_binary_variable_is_rejected_with_status_two(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal freminal-base")
        self.assertEqual(result.returncode, 2)
        self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)

    def test_an_empty_base_binary_variable_is_rejected_with_status_two(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN="")
        self.assertEqual(result.returncode, 2)
        self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)

    def test_a_nonexistent_base_binary_is_rejected_with_status_two(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN=str(self.root / "no-such"))
        self.assertEqual(result.returncode, 2)
        self.assertIn("not an executable file", result.stderr)

    def test_a_non_executable_base_binary_is_rejected_with_status_two(self) -> None:
        path = self.root / "plain"
        path.write_text("#!/bin/sh\n", encoding="utf-8")
        path.chmod(0o644)
        result = self.resolve(PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN=str(path))
        self.assertEqual(result.returncode, 2)
        self.assertIn(f"not an executable file: {path}", result.stderr)

    def test_a_directory_is_not_a_base_binary(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN=str(self.root))
        self.assertEqual(result.returncode, 2)

    def test_a_missing_base_fixture_is_rejected_with_status_two(self) -> None:
        missing = self.root / "old.toml"
        result = self.resolve(
            PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN=str(self.base_bin()), FREMINAL_BASE_CONFIG=str(missing)
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn(f"FREMINAL_BASE_CONFIG is not a file: {missing}", result.stderr)

    def test_an_existing_base_fixture_is_accepted(self) -> None:
        fixture = self.root / "old.toml"
        fixture.write_text("[ui]\n", encoding="utf-8")
        result = self.resolve(
            PARITY_TERMINALS="freminal-base", FREMINAL_BASE_BIN=str(self.base_bin()), FREMINAL_BASE_CONFIG=str(fixture)
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_broken_fixture_is_not_checked_when_the_base_is_not_selected(self) -> None:
        result = self.resolve(PARITY_TERMINALS="freminal", FREMINAL_BASE_CONFIG=str(self.root / "no-such.toml"))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_rejected_base_leaves_the_default_set(self) -> None:
        result = self.run_script(
            'parity_resolve_terminals 2>/dev/null || true; printf "%s" "${EFFECTIVE_TERMINALS[*]}"',
            PARITY_TERMINALS="freminal-base",
        )
        self.assertEqual(result.stdout, CANONICAL)

    def test_every_multi_terminal_command_rejects_a_base_without_a_binary_first(self) -> None:
        for command in ("screen", "steady", "series lab /tmp/x htop", "latency", "pointer-screen",
                        "collector-smoke", "confirm /tmp/x htop", "preflight", "collector-preflight"):  # fmt: skip
            with self.subTest(command=command):
                result = self.run_script(
                    f"parity_resolve_session_env() {{ return 1; }}\nmain {command}",
                    PARITY_TERMINALS="freminal-base",
                )
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)

    def test_a_single_terminal_launch_of_the_base_checks_its_binary_too(self) -> None:
        result = self.run_script(
            "launch_terminal freminal-base blink marker '" + str(self.root / "run") + "'",
            FREMINAL_BASE_BIN=str(self.root / "no-such"),
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("not an executable file", result.stderr)
        self.assertFalse((self.root / "run").exists())

    def test_the_usage_names_the_base_and_its_variables(self) -> None:
        result = self.run_script("usage")
        for text in ("freminal-base", "FREMINAL_BASE_BIN", "FREMINAL_BASE_CONFIG"):
            self.assertIn(text, result.stdout)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class CaptureLoopTests(TerminalsTestCase):
    def capture(self, repeats: int, workloads: str = "idle-steady", **env: str):
        stubs = CAPTURE_STUBS.format(root=self.root)
        return self.run_script(
            f"{stubs}\nSAMPLE_WARMUP=0 SAMPLE_DURATION=1 SAMPLE_REPEATS={repeats}\n"
            f"run_series_capture lab '{self.root}/out' {workloads}",
            **env,
        )

    def launched(self) -> list[str]:
        return [line.split()[1] for line in self.log("launches")]

    def test_the_default_rotation_over_three_terminals_is_unchanged(self) -> None:
        result = self.capture(3)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            [
                "1 freminal", "1 wezterm", "1 ghostty",
                "2 wezterm", "2 ghostty", "2 freminal",
                "3 ghostty", "3 freminal", "3 wezterm",
            ],
        )  # fmt: skip

    def test_four_terminals_rotate_one_place_per_repeat(self) -> None:
        result = self.capture(4, PARITY_TERMINALS=KNOWN, FREMINAL_BASE_BIN=str(self.base_bin()))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            [
                "1 freminal", "1 freminal-base", "1 wezterm", "1 ghostty",
                "2 freminal-base", "2 wezterm", "2 ghostty", "2 freminal",
                "3 wezterm", "3 ghostty", "3 freminal", "3 freminal-base",
                "4 ghostty", "4 freminal", "4 freminal-base", "4 wezterm",
            ],
        )  # fmt: skip

    def test_four_terminals_rotate_back_to_the_start_on_the_fifth_repeat(self) -> None:
        result = self.capture(5, PARITY_TERMINALS=KNOWN, FREMINAL_BASE_BIN=str(self.base_bin()))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("launches")[16:], ["5 freminal", "5 freminal-base", "5 wezterm", "5 ghostty"])

    def test_the_two_builds_alone_alternate_which_goes_first(self) -> None:
        result = self.capture(
            2, PARITY_TERMINALS="freminal freminal-base", FREMINAL_BASE_BIN=str(self.base_bin())
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"), ["1 freminal", "1 freminal-base", "2 freminal-base", "2 freminal"]
        )

    def test_the_four_terminal_window_count_follows_the_set(self) -> None:
        result = self.capture(
            2, "idle-steady typing", PARITY_TERMINALS=KNOWN, FREMINAL_BASE_BIN=str(self.base_bin())
        )
        self.assertIn("spawns 16 sequential windows", result.stdout)

    def test_a_base_without_a_binary_opens_no_window_and_captures_nothing(self) -> None:
        result = self.capture(2, PARITY_TERMINALS=KNOWN)
        self.assertEqual(result.returncode, 2)
        self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)
        self.assertEqual(self.log("launches"), [])
        self.assertFalse((self.root / "out").exists())

    def test_the_default_window_count_is_unchanged(self) -> None:
        result = self.capture(2, "idle-steady typing")
        self.assertIn("spawns 12 sequential windows", result.stdout)

    def test_a_subset_captures_only_those_terminals_and_rotates_among_them(self) -> None:
        result = self.capture(2, PARITY_TERMINALS="ghostty freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("launches"), ["1 freminal", "1 ghostty", "2 ghostty", "2 freminal"])

    def test_a_single_terminal_is_captured_once_per_repeat_and_workload(self) -> None:
        result = self.capture(3, "idle-steady typing", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.launched(), ["freminal"] * 6)
        self.assertIn("spawns 6 sequential windows", result.stdout)

    def test_the_window_count_follows_the_subset(self) -> None:
        result = self.capture(2, "idle-steady typing", PARITY_TERMINALS="wezterm ghostty")
        self.assertIn("spawns 8 sequential windows", result.stdout)

    def test_a_bad_value_opens_no_window_and_captures_nothing(self) -> None:
        result = self.capture(1, PARITY_TERMINALS="freminal nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown terminal in PARITY_TERMINALS: nonsense", result.stderr)
        self.assertEqual(self.log("launches"), [])
        self.assertFalse((self.root / "out").exists())

    def test_the_metadata_records_the_effective_set(self) -> None:
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("wezterm", "ghostty"):
            write_executable(tools / name, f"#!{BASH}\necho '{name} 0.0'\n")
        write_executable(tools / "freminal", f"#!{BASH}\n:\n")
        write_executable(self.session.bin / "lspci", f"#!{BASH}\n:\n")
        for value, expected in ((None, f"terminals={CANONICAL}"), ("ghostty freminal", "terminals=freminal ghostty")):
            with self.subTest(value=value):
                out = self.root / f"meta-{value or 'default'}".replace(" ", "-")
                out.mkdir()
                env = {
                    "WEZTERM_BIN": str(tools / "wezterm"),
                    "GHOSTTY_BIN": str(tools / "ghostty"),
                    "FREMINAL_BIN": str(tools / "freminal"),
                    "PARITY_GPU_PCI": "none",
                }
                if value is not None:
                    env["PARITY_TERMINALS"] = value
                result = self.run_script(
                    f"git() {{ echo deadbeef; }}; parity_resolve_terminals; record_metadata '{out}'", **env
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                lines = (out / "environment.txt").read_text(encoding="utf-8").splitlines()
                self.assertIn(expected, lines)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class PeerRequirementTests(TerminalsTestCase):
    """A peer terminal is checked, run and recorded only when the effective set
    names it. WEZTERM_BIN and GHOSTTY_BIN point at paths that do not exist unless a
    test installs one, so a check that still touched an unselected peer would fail."""

    def setUp(self) -> None:
        super().setUp()
        self.tools = self.root / "tools"
        self.tools.mkdir()
        write_executable(self.tools / "freminal", f"#!{BASH}\n:\n")
        write_executable(self.tools / "freminal-base", f"#!{BASH}\n:\n")
        write_executable(self.session.bin / "lspci", f"#!{BASH}\n:\n")

    def install(self, name: str) -> None:
        write_executable(self.tools / name, f"#!{BASH}\necho '{name} 0.0'\n")

    def env(self, **extra: str) -> dict[str, str]:
        env = {
            "WEZTERM_BIN": str(self.tools / "wezterm"),
            "GHOSTTY_BIN": str(self.tools / "ghostty"),
            "FREMINAL_BIN": str(self.tools / "freminal"),
            "PARITY_GPU_PCI": "none",
        }
        env.update(extra)
        return env

    def preflight(self, **extra: str):
        return self.run_script(
            """
            require_command() { :; }
            parity_require_system_bash() { :; }
            parity_resource_guard() { :; }
            parity_preflight_tool() { :; }
            parity_resolve_terminals || exit
            preflight
            """,
            **self.env(**extra),
        )

    def metadata(self, **extra: str) -> list[str]:
        out = self.root / "meta"
        out.mkdir(exist_ok=True)
        result = self.run_script(
            f"git() {{ echo deadbeef; }}; parity_resolve_terminals; record_metadata '{out}'",
            **self.env(**extra),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return (out / "environment.txt").read_text(encoding="utf-8").splitlines()

    def test_a_freminal_only_subset_preflights_without_either_peer(self) -> None:
        result = self.preflight(PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("missing pinned", result.stderr)
        self.assertIn("Preflight passed", result.stdout)

    def test_a_freminal_only_subset_records_the_peers_as_not_selected(self) -> None:
        lines = self.metadata(PARITY_TERMINALS="freminal")
        self.assertIn("wezterm_bin=not-selected", lines)
        self.assertIn("ghostty_bin=not-selected", lines)
        self.assertIn("terminals=freminal", lines)
        self.assertFalse([line for line in lines if line.startswith(("wezterm_bin_sha256", "ghostty_bin_sha256"))])

    def test_a_subset_without_freminal_records_it_as_not_selected_and_never_hashes_it(self) -> None:
        self.install("ghostty")
        lines = self.metadata(
            PARITY_TERMINALS="freminal-base ghostty",
            FREMINAL_BIN=str(self.tools / "no-such-freminal"),
            FREMINAL_BASE_BIN=str(self.tools / "freminal-base"),
        )
        self.assertIn("freminal_bin=not-selected", lines)
        self.assertFalse([line for line in lines if line.startswith("freminal_bin_sha256=")])
        self.assertIn("terminals=freminal-base ghostty", lines)

    def test_a_subset_with_freminal_records_its_binary_and_checksum(self) -> None:
        lines = self.metadata(PARITY_TERMINALS="freminal")
        self.assertIn(f"freminal_bin={self.tools}/freminal", lines)
        self.assertTrue(any(line.startswith("freminal_bin_sha256=") and len(line) > 20 for line in lines))
        self.assertNotIn("freminal_bin=not-selected", lines)

    def test_a_subset_with_wezterm_still_requires_wezterm_but_not_ghostty(self) -> None:
        result = self.preflight(PARITY_TERMINALS="freminal wezterm")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"missing pinned WezTerm: {self.tools}/wezterm", result.stderr)
        self.assertNotIn("Ghostty", result.stderr)
        self.install("wezterm")
        result = self.preflight(PARITY_TERMINALS="freminal wezterm")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_subset_with_wezterm_records_wezterm_and_not_ghostty(self) -> None:
        self.install("wezterm")
        lines = self.metadata(PARITY_TERMINALS="wezterm freminal")
        self.assertIn(f"wezterm_bin={self.tools}/wezterm", lines)
        self.assertTrue(any(line.startswith("wezterm_bin_sha256=") for line in lines))
        self.assertIn("wezterm 0.0", lines)
        self.assertIn("ghostty_bin=not-selected", lines)
        self.assertFalse([line for line in lines if line.startswith("ghostty_bin_sha256")])

    def test_a_subset_with_ghostty_requires_ghostty_but_not_wezterm(self) -> None:
        result = self.preflight(PARITY_TERMINALS="ghostty")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"missing pinned Ghostty: {self.tools}/ghostty", result.stderr)
        self.assertNotIn("WezTerm", result.stderr)

    def test_a_subset_without_freminal_preflights_with_no_freminal_binary(self) -> None:
        self.install("ghostty")
        result = self.preflight(
            PARITY_TERMINALS="freminal-base ghostty",
            FREMINAL_BIN=str(self.tools / "no-such-freminal"),
            FREMINAL_BASE_BIN=str(self.tools / "freminal-base"),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("FREMINAL_BIN", result.stderr)
        self.assertIn("Preflight passed", result.stdout)

    def test_a_subset_with_freminal_still_requires_the_freminal_binary(self) -> None:
        result = self.preflight(PARITY_TERMINALS="freminal", FREMINAL_BIN=str(self.tools / "no-such-freminal"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("Set FREMINAL_BIN or build target/release/freminal", result.stderr)

    def test_the_default_set_still_requires_the_freminal_binary(self) -> None:
        self.install("wezterm")
        self.install("ghostty")
        result = self.preflight(FREMINAL_BIN=str(self.tools / "no-such-freminal"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("Set FREMINAL_BIN or build target/release/freminal", result.stderr)

    def test_the_freminal_only_scope_still_requires_the_freminal_binary(self) -> None:
        result = self.preflight(PARITY_SCOPE="freminal-only", FREMINAL_BIN=str(self.tools / "no-such-freminal"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("Set FREMINAL_BIN or build target/release/freminal", result.stderr)

    def test_the_default_set_still_requires_both_peers(self) -> None:
        result = self.preflight()
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing pinned WezTerm", result.stderr)
        self.install("wezterm")
        result = self.preflight()
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing pinned Ghostty", result.stderr)
        self.install("ghostty")
        result = self.preflight()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_default_metadata_records_both_peers_in_full(self) -> None:
        self.install("wezterm")
        self.install("ghostty")
        lines = self.metadata()
        self.assertEqual(
            [line for line in lines if not line.startswith("terminals=") and ("wezterm" in line or "ghostty" in line)],
            [
                f"wezterm_bin={self.tools}/wezterm",
                next(line for line in lines if line.startswith("wezterm_bin_sha256=")),
                "wezterm 0.0",
                f"ghostty_bin={self.tools}/ghostty",
                next(line for line in lines if line.startswith("ghostty_bin_sha256=")),
                "ghostty 0.0",
            ],
        )
        # No peer is left out of the default set. The second build is: it is
        # only ever measured when named.
        self.assertEqual(
            [line for line in lines if "not-selected" in line], ["freminal_base_bin=not-selected"]
        )

    def test_the_default_metadata_still_fails_without_a_peer(self) -> None:
        out = self.root / "meta"
        out.mkdir()
        result = self.run_script(
            f"git() {{ echo deadbeef; }}; parity_resolve_terminals; record_metadata '{out}'", **self.env()
        )
        self.assertNotEqual(result.returncode, 0)

    def test_the_default_metadata_records_the_base_as_not_selected(self) -> None:
        self.install("wezterm")
        self.install("ghostty")
        lines = self.metadata(FREMINAL_BASE_BIN=str(self.tools / "freminal-base"))
        self.assertIn("freminal_base_bin=not-selected", lines)
        self.assertFalse([line for line in lines if line.startswith("freminal_base_") and "not-selected" not in line])

    def test_a_selected_base_is_recorded_with_its_binary_and_the_default_fixture(self) -> None:
        self.install("wezterm")
        base = self.tools / "freminal-base"
        write_executable(base, f"#!{BASH}\necho base-build\n")
        lines = self.metadata(PARITY_TERMINALS="freminal freminal-base wezterm", FREMINAL_BASE_BIN=str(base))
        digest = hashlib.sha256(base.read_bytes()).hexdigest()
        self.assertIn(f"freminal_base_bin={base}", lines)
        self.assertIn(f"freminal_base_bin_sha256={digest}", lines)
        self.assertIn("freminal_base_config=default", lines)
        self.assertFalse([line for line in lines if line.startswith("freminal_base_config_sha256")])
        self.assertIn("terminals=freminal freminal-base wezterm", lines)
        self.assertNotIn("freminal_base_bin=not-selected", lines)
        # The first build's own lines are still there, and are the first build's.
        self.assertIn(f"freminal_bin={self.tools}/freminal", lines)

    def test_an_overridden_base_fixture_is_recorded_with_its_path_and_checksum(self) -> None:
        fixture = self.root / "old-freminal.toml"
        fixture.write_text("[cursor]\nblink = @CURSOR_BLINK@\n", encoding="utf-8")
        lines = self.metadata(
            PARITY_TERMINALS="freminal freminal-base",
            FREMINAL_BASE_BIN=str(self.tools / "freminal-base"),
            FREMINAL_BASE_CONFIG=str(fixture),
        )
        self.assertIn(f"freminal_base_config={fixture}", lines)
        self.assertIn(f"freminal_base_config_sha256={hashlib.sha256(fixture.read_bytes()).hexdigest()}", lines)
        self.assertNotIn("freminal_base_config=default", lines)

    def test_a_subset_with_the_base_and_no_peer_needs_no_peer_installed(self) -> None:
        lines = self.metadata(
            PARITY_TERMINALS="freminal freminal-base", FREMINAL_BASE_BIN=str(self.tools / "freminal-base")
        )
        self.assertIn("wezterm_bin=not-selected", lines)
        self.assertIn("ghostty_bin=not-selected", lines)
        self.assertIn("terminals=freminal freminal-base", lines)

    def run_main(self, command: str, **extra: str):
        return self.run_script(
            f"""
            require_command() {{ :; }}
            parity_require_system_bash() {{ :; }}
            parity_resource_guard() {{ :; }}
            parity_preflight_tool() {{ :; }}
            parity_resolve_session_env() {{ return 0; }}
            collector_preflight() {{ :; }}
            main {command}
            """,
            **self.env(**extra),
        )

    def test_the_preflight_commands_resolve_the_set_themselves(self) -> None:
        for command in ("preflight", "collector-preflight"):
            with self.subTest(command=command):
                result = self.run_main(command, PARITY_TERMINALS="freminal")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("Preflight passed", result.stdout)
                result = self.run_main(command, PARITY_TERMINALS="freminal wezterm")
                self.assertEqual(result.returncode, 1)
                self.assertIn("missing pinned WezTerm", result.stderr)

    def test_the_preflight_commands_reject_a_bad_value_they_would_otherwise_use(self) -> None:
        for command in ("preflight", "collector-preflight"):
            with self.subTest(command=command):
                result = self.run_main(command, PARITY_TERMINALS="kitty")
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("unknown terminal in PARITY_TERMINALS: kitty", result.stderr)

    def test_under_the_freminal_only_scope_the_variable_stays_unread(self) -> None:
        result = self.run_main("preflight", PARITY_TERMINALS="kitty", PARITY_SCOPE="freminal-only")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("PARITY_TERMINALS", result.stderr)

    def test_a_base_subset_preflights_with_a_binary_and_is_rejected_without(self) -> None:
        result = self.run_main(
            "preflight", PARITY_TERMINALS="freminal freminal-base", FREMINAL_BASE_BIN=str(self.tools / "freminal-base")
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Preflight passed", result.stdout)
        result = self.run_main("preflight", PARITY_TERMINALS="freminal freminal-base")
        self.assertEqual(result.returncode, 2)
        self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)

    def test_the_default_preflight_command_is_unchanged(self) -> None:
        result = self.run_main("preflight")
        self.assertEqual(result.returncode, 1)
        self.assertIn("missing pinned WezTerm", result.stderr)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class SummaryTests(TerminalsTestCase):
    def series(self, command: str, **env: str):
        stubs = PASS_STUBS.format(root=self.root)
        out = self.root / "out"
        out.mkdir(exist_ok=True)
        return self.run_script(
            f"{stubs}\nSAMPLE_REPEATS=2\n{command.format(out=out)}", **env
        )

    def test_the_full_set_still_gets_the_paired_summary(self) -> None:
        result = self.series("run_series lab {out} htop")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("summarize.py --expected-repeats 2", call)
        self.assertIn('--terminals freminal wezterm ghostty', call)
        self.assertEqual((self.root / "out" / "lab-summary.txt").read_text(encoding="utf-8"), "summary text\n")
        self.assertNotIn("no paired summary", result.stdout)

    def test_a_single_terminal_skips_the_summary_and_names_the_samples_csv(self) -> None:
        result = self.series("run_series lab {out} htop", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("python.log"), [])
        self.assertFalse((self.root / "out" / "lab-summary.txt").exists())
        self.assertIn("has no paired summary", result.stdout)
        self.assertIn("PARITY_TERMINALS=freminal", result.stdout)
        self.assertIn(f"{self.root}/out/lab-samples.csv", result.stdout)
        self.assertIn(f"{self.root}/out/lab-threads.csv", result.stdout)
        self.assertIn(f"Parity raw results: {self.root}/out", result.stdout)

    def test_a_measured_series_with_one_terminal_names_both_csvs_and_skips_the_summary(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop watch", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("python.log"), [])
        self.assertFalse((self.root / "out" / "lab-summary.txt").exists())
        self.assertIn("no paired summary", result.stdout)
        self.assertIn(
            f"{self.root}/out/lab-samples.csv {self.root}/out/lab-frames.csv {self.root}/out/lab-threads.csv",
            result.stdout,
        )
        # 2 workloads x 1 terminal x (2 repeats + 1 frame pass) = 6 windows.
        self.assertIn("spawn 6 sequential windows", result.stdout)

    def test_two_peers_alone_have_nothing_to_pair_and_skip_the_summary(self) -> None:
        result = self.series("run_series lab {out} htop", PARITY_TERMINALS="wezterm ghostty")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("python.log"), [])
        self.assertIn("has no paired summary", result.stdout)

    def test_a_two_terminal_set_gets_the_summary(self) -> None:
        for value in ("freminal ghostty", "freminal wezterm"):
            with self.subTest(value=value):
                result = self.series("run_series lab {out} htop", PARITY_TERMINALS=value)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("summarize.py --expected-repeats 2", self.log("python.log")[-1])
                self.assertIn(f"--terminals {value} ", self.log("python.log")[-1])
                self.assertEqual(
                    (self.root / "out" / "lab-summary.txt").read_text(encoding="utf-8"), "summary text\n"
                )
                self.assertNotIn("no paired summary", result.stdout)

    def test_a_measured_series_with_two_terminals_gets_the_summary_with_frames(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop watch", PARITY_TERMINALS="freminal ghostty")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("--frames", call)
        self.assertIn("--terminals freminal ghostty ", call)
        self.assertIn(f"{self.root}/out/lab-frames.csv {self.root}/out/lab-samples.csv", call)
        self.assertEqual((self.root / "out" / "lab-summary.txt").read_text(encoding="utf-8"), "summary text\n")
        # 2 workloads x 2 terminals x (2 repeats + 1 frame pass) = 12 windows.
        self.assertIn("spawn 12 sequential windows", result.stdout)

    def test_the_four_terminal_set_gets_the_summary_and_its_window_count(self) -> None:
        result = self.series(
            "run_measured_series lab {out} 10 2 htop watch",
            PARITY_TERMINALS=KNOWN,
            FREMINAL_BASE_BIN=str(self.base_bin()),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("--frames", call)
        self.assertIn(f"--terminals {KNOWN} ", call)
        # 2 workloads x 4 terminals x (2 repeats + 1 frame pass) = 24 windows.
        self.assertIn("spawn 24 sequential windows", result.stdout)

    def test_a_measured_series_with_the_full_set_still_summarises(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop watch")
        self.assertEqual(result.returncode, 0, result.stderr)
        (call,) = self.log("python.log")
        self.assertIn("--frames", call)
        self.assertIn("--terminals freminal wezterm ghostty ", call)
        # 2 workloads x 3 terminals x (2 repeats + 1 frame pass) = 18 windows.
        self.assertIn("spawn 18 sequential windows", result.stdout)

    def test_a_bad_value_stops_a_series_before_any_pass(self) -> None:
        result = self.series("run_measured_series lab {out} 10 2 htop", PARITY_TERMINALS="nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(self.log("capture.log"), [])
        self.assertEqual(self.log("frames.log"), [])
        self.assertNotIn("sequential windows", result.stdout)

    def test_the_frame_pass_visits_the_base_in_its_canonical_place(self) -> None:
        stubs = CAPTURE_STUBS.format(root=self.root)
        result = self.run_script(
            f"""
            {stubs}
            capture_frames_one() {{ printf '%s %s\\n' "$2" "$3" >>'{self.root}/frames-launches'; }}
            run_steady_frames '{self.root}' '{self.root}/frames.csv' htop
            """,
            PARITY_TERMINALS="ghostty freminal-base freminal",
            FREMINAL_BASE_BIN=str(self.base_bin()),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("frames-launches"), ["htop freminal", "htop freminal-base", "htop ghostty"])

    def test_the_frame_pass_visits_only_the_chosen_terminals(self) -> None:
        stubs = CAPTURE_STUBS.format(root=self.root)
        result = self.run_script(
            f"""
            {stubs}
            capture_frames_one() {{ printf '%s %s\\n' "$2" "$3" >>'{self.root}/frames-launches'; }}
            run_steady_frames '{self.root}' '{self.root}/frames.csv' htop watch
            """,
            PARITY_TERMINALS="ghostty freminal",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("frames-launches"),
            ["htop freminal", "htop ghostty", "watch freminal", "watch ghostty"],
        )


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LatencyTests(TerminalsTestCase):
    def latency(self, **env: str):
        return self.run_script(
            f"""
            ASSUME_READY=true
            latency_preflight() {{ :; }}
            record_metadata() {{ :; }}
            python3() {{ :; }}
            capture_latency_one() {{ printf '%s %s\\n' "$2" "$3" >>'{self.root}/launches'; }}
            run_latency '{self.root}/out'
            """,
            PARITY_LATENCY_REPEATS="2",
            **env,
        )

    def test_the_default_latency_pass_visits_all_three(self) -> None:
        result = self.latency()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            ["1 freminal", "1 wezterm", "1 ghostty", "2 wezterm", "2 ghostty", "2 freminal"],
        )
        self.assertIn("spawns 6 sequential windows (2 per terminal)", result.stdout)

    def test_a_subset_latency_pass_visits_only_the_chosen_terminals(self) -> None:
        result = self.latency(PARITY_TERMINALS="wezterm freminal")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log("launches"), ["1 freminal", "1 wezterm", "2 wezterm", "2 freminal"])
        self.assertIn("spawns 4 sequential windows (2 per terminal)", result.stdout)

    def test_the_latency_pass_rotates_four_terminals(self) -> None:
        result = self.latency(PARITY_TERMINALS=KNOWN, FREMINAL_BASE_BIN=str(self.base_bin()))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("launches"),
            [
                "1 freminal", "1 freminal-base", "1 wezterm", "1 ghostty",
                "2 freminal-base", "2 wezterm", "2 ghostty", "2 freminal",
            ],
        )  # fmt: skip
        self.assertIn("spawns 8 sequential windows (2 per terminal)", result.stdout)

    def test_a_bad_value_stops_the_latency_pass_before_any_window(self) -> None:
        result = self.latency(PARITY_TERMINALS="freminal freminal")
        self.assertEqual(result.returncode, 2)
        self.assertIn("given twice", result.stderr)
        self.assertEqual(self.log("launches"), [])


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class MainTests(TerminalsTestCase):
    """`main` rejects a bad PARITY_TERMINALS before it resolves the session or
    opens anything. The session step is stubbed to fail, so a command that skipped
    the validation would exit 1 here, not 2, and still open no window."""

    def main(self, command: str, **env: str):
        return self.run_script(
            f"parity_resolve_session_env() {{ return 1; }}\nmain {command}",
            **env,
        )

    def test_every_multi_terminal_command_rejects_an_unknown_terminal_first(self) -> None:
        for command in (
            "screen",
            "steady",
            "series lab /tmp/x htop",
            "latency",
            "pointer-screen",
            "collector-smoke",
            "confirm /tmp/x htop",
        ):
            with self.subTest(command=command):
                result = self.main(command, PARITY_TERMINALS="kitty")
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("unknown terminal in PARITY_TERMINALS: kitty", result.stderr)

    def test_a_valid_subset_gets_past_the_validation(self) -> None:
        result = self.main("screen", PARITY_TERMINALS="freminal")
        self.assertEqual(result.returncode, 1)
        self.assertNotIn("PARITY_TERMINALS", result.stderr)

    def test_the_single_terminal_commands_ignore_the_variable(self) -> None:
        for command in ("smoke freminal blink", "frametimes", "collector-smoke-one freminal"):
            with self.subTest(command=command):
                result = self.main(command, PARITY_TERMINALS="kitty")
                self.assertNotIn("unknown terminal in PARITY_TERMINALS", result.stderr)

    def single_terminal(self, command: str, **env: str):
        marker = self.root / "session-touched"
        script = f"""
            parity_resolve_session_env() {{ printf resolve >>'{marker}'; return 0; }}
            parity_session_guard() {{ printf guard >>'{marker}'; return 0; }}
            smoke() {{ printf 'smoke %s\\n' "$*" >>'{marker}'; }}
            run_collector_smoke_one() {{ printf 'one %s\\n' "$*" >>'{marker}'; }}
            main {command}
            """
        return self.run_script(script, **env)

    def test_a_single_terminal_command_for_the_base_checks_its_binary_before_any_session_work(self) -> None:
        for command in ("smoke freminal-base blink", "collector-smoke-one freminal-base"):
            with self.subTest(command=command):
                result = self.single_terminal(command)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("FREMINAL_BASE_BIN is not set", result.stderr)
                self.assertFalse((self.root / "session-touched").exists())

    def test_a_single_terminal_command_for_the_base_with_a_binary_goes_on_to_the_session(self) -> None:
        for command in ("smoke freminal-base blink", "collector-smoke-one freminal-base"):
            with self.subTest(command=command):
                (self.root / "session-touched").unlink(missing_ok=True)
                result = self.single_terminal(command, FREMINAL_BASE_BIN=str(self.base_bin()))
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue((self.root / "session-touched").read_text(encoding="utf-8").startswith("resolve"))

    def test_a_single_terminal_command_for_another_terminal_needs_no_base(self) -> None:
        for command in ("smoke freminal blink", "smoke wezterm blink", "collector-smoke-one ghostty"):
            with self.subTest(command=command):
                result = self.single_terminal(command)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertNotIn("FREMINAL_BASE_BIN", result.stderr)

    def test_the_usage_documents_the_variable(self) -> None:
        result = self.run_script("usage")
        self.assertIn("PARITY_TERMINALS", result.stdout)


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class LaunchTests(TerminalsTestCase):
    """What launch_terminal runs for each Freminal build, observed through stub
    binaries that record how they were started. The window wait is replaced by a
    function that records its arguments and fails, so no window is needed and the
    launch ends there."""

    RECORDER = """#!{bash}
printf '%s\\n' "$0" >"${{HOME}}/../self"
printf '%s\\n' "$@" >"${{HOME}}/../argv"
while IFS= read -r line || [[ -n ${{line}} ]]; do printf '%s\\n' "${{line}}"; done <"$2" >"${{HOME}}/../fixture-seen"
declare -x >"${{HOME}}/../env"
"""

    def setUp(self) -> None:
        super().setUp()
        self.head = self.root / "tools" / "freminal"
        self.head.parent.mkdir(exist_ok=True)
        write_executable(self.head, self.RECORDER.format(bash=BASH))
        self.base = self.root / "tools" / "freminal-base"
        write_executable(self.base, self.RECORDER.format(bash=BASH))

    def launch(self, terminal: str, run: str, **env: str):
        run_dir = self.root / run
        script = f"""
        parity_wait_new_window() {{ printf '%s\\n' "$*" >'{self.root}/wait-{run}'; return 1; }}
        launch_terminal {terminal} blink marker-{run} '{run_dir}' || true
        wait
        """
        environment = {"USER": os.environ.get("USER", "tester")}
        environment.update(env)
        result = self.run_script(script, **environment)
        self.assertEqual(result.returncode, 0, result.stderr)
        return run_dir

    def read(self, run_dir: Path, name: str) -> str:
        return (run_dir / name).read_text(encoding="utf-8")

    def test_the_base_is_launched_exactly_like_the_first_build_with_its_own_binary(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        head_dir = self.launch("freminal", "head", **env)
        base_dir = self.launch("freminal-base", "base", **env)
        head_argv = self.read(head_dir, "argv").splitlines()
        base_argv = self.read(base_dir, "argv").splitlines()
        shell = [a for a in head_argv if a.endswith("/bash")]
        self.assertEqual(head_argv, ["--config", f"{head_dir}/freminal.toml", "--", *shell[:1], "--noprofile", "--rcfile", f"{head_dir}/shell.rc", "-i"])
        self.assertEqual(base_argv, ["--config", f"{base_dir}/freminal.toml", "--", *shell[:1], "--noprofile", "--rcfile", f"{base_dir}/shell.rc", "-i"])

    def test_the_base_gets_the_same_isolated_environment_and_log_filter(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        base_dir = self.launch("freminal-base", "base", **env)
        recorded = self.read(base_dir, "env")
        self.assertIn(f'declare -x HOME="{base_dir}/home"', recorded)
        self.assertIn(f'declare -x XDG_CONFIG_HOME="{base_dir}/config"', recorded)
        self.assertIn(f'declare -x XDG_STATE_HOME="{base_dir}/state"', recorded)
        self.assertIn(f'declare -x PARITY_READY_FILE="{base_dir}/ready"', recorded)
        self.assertRegex(recorded, r'declare -x RUST_LOG="none,freminal::frame_profiling=debug')
        # The binary that ran is the base's, not the first build's.
        self.assertEqual(self.read(base_dir, "self").strip(), str(self.base))

    def test_the_first_build_still_runs_its_own_binary(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        head_dir = self.launch("freminal", "head", **env)
        self.assertEqual(self.read(head_dir, "self").strip(), str(self.head))

    def test_the_base_seeds_the_first_run_state_like_the_first_build(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        base_dir = self.launch("freminal-base", "base", **env)
        self.assertEqual(
            (base_dir / "state" / "freminal" / "state.toml").read_text(encoding="utf-8"),
            "first_run_complete = true\n",
        )

    def test_the_base_logs_where_every_log_reader_looks(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        base_dir = self.launch("freminal-base", "base", **env)
        self.assertTrue((base_dir / "freminal.stdout.log").exists())
        self.assertTrue((base_dir / "freminal.stderr.log").exists())
        self.assertFalse((base_dir / "freminal-base.stdout.log").exists())

    def test_the_base_window_is_waited_for_as_a_freminal_window_in_its_own_config_root(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        base_dir = self.launch("freminal-base", "base", **env)
        head_dir = self.launch("freminal", "head", **env)
        self.assertEqual(
            self.read(self.root, "wait-base").strip(), f"{base_dir}/preexisting-windows freminal {base_dir}/config"
        )
        self.assertEqual(
            self.read(self.root, "wait-head").strip(), f"{head_dir}/preexisting-windows freminal {head_dir}/config"
        )

    def test_both_builds_render_the_shared_fixture_by_default(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        shared = (PARITY / "freminal.toml").read_text(encoding="utf-8").replace("@CURSOR_BLINK@", "true")
        for terminal, run in (("freminal", "head"), ("freminal-base", "base")):
            with self.subTest(terminal=terminal):
                run_dir = self.launch(terminal, run, **env)
                self.assertEqual((run_dir / "freminal.toml").read_text(encoding="utf-8"), shared)
                self.assertEqual(self.read(run_dir, "fixture-seen"), shared)

    def test_the_fixture_override_applies_to_the_base_only_and_is_token_substituted(self) -> None:
        override = self.root / "old.toml"
        override.write_text("# old build\n[cursor]\nblink = @CURSOR_BLINK@\n", encoding="utf-8")
        env = {
            "FREMINAL_BIN": str(self.head),
            "FREMINAL_BASE_BIN": str(self.base),
            "FREMINAL_BASE_CONFIG": str(override),
        }
        base_dir = self.launch("freminal-base", "base", **env)
        head_dir = self.launch("freminal", "head", **env)
        self.assertEqual(
            (base_dir / "freminal.toml").read_text(encoding="utf-8"), "# old build\n[cursor]\nblink = true\n"
        )
        shared = (PARITY / "freminal.toml").read_text(encoding="utf-8").replace("@CURSOR_BLINK@", "true")
        self.assertEqual((head_dir / "freminal.toml").read_text(encoding="utf-8"), shared)

    def test_the_other_fixtures_are_rendered_for_the_base_too(self) -> None:
        env = {"FREMINAL_BIN": str(self.head), "FREMINAL_BASE_BIN": str(self.base)}
        base_dir = self.launch("freminal-base", "base", **env)
        self.assertIn("marker-base", (base_dir / "shell.rc").read_text(encoding="utf-8"))


@unittest.skipUnless(BASH and JQ, "needs bash and jq")
class FreminalBuildSiteTests(TerminalsTestCase):
    """Every per-terminal step that singles out Freminal treats both builds alike."""

    def test_both_builds_are_freminal_builds_and_the_peers_are_not(self) -> None:
        for terminal, expected in (("freminal", "yes"), ("freminal-base", "yes"), ("wezterm", "no"), ("ghostty", "no")):
            with self.subTest(terminal=terminal):
                result = self.run_script(f"parity_is_freminal_build {terminal} && echo yes || echo no")
                self.assertEqual(result.stdout.strip(), expected)

    def test_both_builds_share_one_log_stem_and_the_peers_keep_theirs(self) -> None:
        for terminal, stem in (("freminal", "freminal"), ("freminal-base", "freminal"), ("wezterm", "wezterm"), ("ghostty", "ghostty")):
            with self.subTest(terminal=terminal):
                result = self.run_script(f"parity_log_stem {terminal}")
                self.assertEqual(result.stdout.strip(), stem)

    def window(self, terminal: str) -> list[str]:
        """Run frame_window_open for TERMINAL with every window step stubbed."""
        result = self.run_script(
            f"""
            window_guards() {{ :; }}
            interaction_notice() {{ :; }}
            launch_terminal() {{ LAUNCHED_PID=1 LAUNCHED_SHELL_PID=2; }}
            verify_series_geometry() {{ :; }}
            prepare_workload_before_warmup() {{ :; }}
            verify_grid() {{ :; }}
            verify_grid_stable() {{ :; }}
            assert_workload_live() {{ :; }}
            SAMPLE_WARMUP=0
            verify_freminal_renderer() {{ printf 'renderer %s\\n' "$1" >>'{self.root}/calls'; }}
            frame_window_open '{self.root}/run' idle-steady {terminal} marker phase
            printf 'log %s\\n' "${{FRAME_LOG}}" >>'{self.root}/calls'
            """,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return self.log("calls")

    def test_the_frame_pass_checks_the_renderer_and_reads_the_freminal_log_for_the_base(self) -> None:
        self.assertEqual(
            self.window("freminal-base"),
            [f"renderer {self.root}/run", f"log {self.root}/run/freminal.stderr.log"],
        )

    def test_the_frame_pass_is_unchanged_for_the_first_build_and_the_peers(self) -> None:
        self.assertEqual(
            self.window("freminal"), [f"renderer {self.root}/run", f"log {self.root}/run/freminal.stderr.log"]
        )

    def test_the_frame_pass_checks_no_renderer_for_a_peer(self) -> None:
        self.assertEqual(self.window("wezterm"), [f"log {self.root}/run/wezterm.stderr.log"])

    def capture(self, terminal: str) -> list[str]:
        result = self.run_script(
            f"""
            window_guards() {{ :; }}
            interaction_notice() {{ :; }}
            launch_terminal() {{ LAUNCHED_PID=1 LAUNCHED_SHELL_PID=1; OWNED_START_TIMES[1]=1; }}
            verify_series_geometry() {{ :; }}
            prepare_workload_before_warmup() {{ :; }}
            verify_grid() {{ :; }}
            verify_grid_stable() {{ :; }}
            record_gpu_status() {{ :; }}
            assert_workload_live() {{ :; }}
            start_workload_after_warmup() {{ :; }}
            capture_collectors() {{ :; }}
            append_sample_csv() {{ :; }}
            parity_terminate_tree() {{ :; }}
            SAMPLE_WARMUP=0
            verify_freminal_renderer() {{ printf 'renderer\\n' >>'{self.root}/calls'; }}
            capture_one '{self.root}/out' 1 idle-steady {terminal} '{self.root}/s.csv'
            """,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return self.log("calls")

    def test_the_cpu_pass_checks_the_renderer_of_both_builds_and_no_peer(self) -> None:
        self.assertEqual(self.capture("freminal"), ["renderer"])
        (self.root / "calls").unlink()
        self.assertEqual(self.capture("freminal-base"), ["renderer"])
        (self.root / "calls").unlink()
        self.assertEqual(self.capture("wezterm"), [])

    def test_the_cpu_pass_keeps_the_base_in_its_own_raw_directory(self) -> None:
        result = self.run_script(
            f"""
            window_guards() {{ :; }}
            interaction_notice() {{ :; }}
            launch_terminal() {{ printf '%s\\n' "$4" >>'{self.root}/runs'; LAUNCHED_PID=1 LAUNCHED_SHELL_PID=1; OWNED_START_TIMES[1]=1; }}
            verify_series_geometry() {{ :; }}
            prepare_workload_before_warmup() {{ :; }}
            verify_grid() {{ :; }}
            verify_grid_stable() {{ :; }}
            record_gpu_status() {{ :; }}
            verify_freminal_renderer() {{ :; }}
            assert_workload_live() {{ :; }}
            start_workload_after_warmup() {{ :; }}
            capture_collectors() {{ :; }}
            append_sample_csv() {{ :; }}
            parity_terminate_tree() {{ :; }}
            SAMPLE_WARMUP=0
            capture_one '{self.root}/out' 2 idle-steady freminal-base '{self.root}/s.csv'
            capture_one '{self.root}/out' 2 idle-steady freminal '{self.root}/s.csv'
            """,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.log("runs"),
            [f"{self.root}/out/raw/idle-steady/repeat-2/freminal-base", f"{self.root}/out/raw/idle-steady/repeat-2/freminal"],
        )


if __name__ == "__main__":
    os.environ.pop("PARITY_TERMINALS", None)
    unittest.main()
