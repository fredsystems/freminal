# shellcheck shell=bash
# Workload definitions shared by the terminal parity runner. Sourced by
# run-matrix.sh (and read by the marked-workload integration test); never
# executed directly.

set -euo pipefail

readonly PARITY_SYSTEM_BASH="/run/current-system/sw/bin/bash"
declare -gx PARITY_NEW_WINDOW_ADDRESS=''
declare -gx PARITY_NEW_WINDOW_PID=''

# OSC 133 byte sequences for the sustained-output-marked workload. Freminal
# only records a prompt row and command block for markers tagged
# `freminal=1;fid=<id>` (freminal-common `parse_ftcs_params`); WezTerm and
# Ghostty ignore the extra key=value options. These printf formats are the
# single source of truth: a unit test in freminal-terminal-emulator reads this
# file and replays exactly these bytes, so changing them here without updating
# that test fails `cargo test`. `%d` is the per-burst command id.
readonly PARITY_MARKED_PROMPT_FORMAT='\033]133;A;freminal=1;fid=%d\007Parity prompt>\033]133;B;freminal=1;fid=%d\007\033]133;C;freminal=1;fid=%d\007'
readonly PARITY_MARKED_FINISH_FORMAT='\033]133;D;0;freminal=1;fid=%d\007'

# Workload tools resolve from the BTOP_BIN, HTOP_BIN and WATCH_BIN variables the
# runner sets from pins.sh (or from the environment), never from PATH, so a
# measurement always names the exact binary it ran. They are checked only when a
# workload that needs them is about to run, so sourcing this file never fails on
# a host where a pin has not been realised.
#
# parity_tool_bin NAME PATH ATTR prints PATH when it is executable; otherwise it
# names the nixpkgs build command that realises the pin and fails.
parity_tool_bin() {
	local name=$1 path=$2 attr=$3
	if [[ -x ${path} ]]; then
		printf '%s\n' "${path}"
		return 0
	fi
	printf '%s workload requires %s, which is not executable: %s\n' \
		"${name}" "${name}" "${path:-<unset>}" >&2
	printf 'realise the pinned build with: nix build github:NixOS/nixpkgs/%s#%s\n' \
		"${PARITY_NIXPKGS_REV:-<unset>}" "${attr}" >&2
	return 1
}

parity_btop_bin() {
	parity_tool_bin btop "${BTOP_BIN:-}" "${PARITY_BTOP_ATTR:-btop}"
}

parity_htop_bin() {
	parity_tool_bin htop "${HTOP_BIN:-}" "${PARITY_HTOP_ATTR:-htop}"
}

parity_watch_bin() {
	parity_tool_bin watch "${WATCH_BIN:-}" "${PARITY_WATCH_ATTR:-procps}"
}

# Fail before any window spawns when a workload's tool is missing.
parity_workload_preflight() {
	case "$1" in
	btop | btop-default) parity_btop_bin >/dev/null ;;
	htop) parity_htop_bin >/dev/null ;;
	watch) parity_watch_bin >/dev/null ;;
	esac
}

parity_require_system_bash() {
	if [[ ! -x "${PARITY_SYSTEM_BASH}" ]]; then
		printf 'The parity runner requires %s (NixOS bash-interactive).\n' "${PARITY_SYSTEM_BASH}" >&2
		return 1
	fi
}

parity_replace_token() {
	local file=$1 token=$2 value=$3
	python3 - "${file}" "${token}" "${value}" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
token = f"@{sys.argv[2]}@"
path.write_text(path.read_text(encoding="utf-8").replace(token, sys.argv[3]), encoding="utf-8")
PY
}

parity_render_fixtures() {
	local source_dir=$1 run_dir=$2 _terminal=$3 cursor=$4 marker=$5
	local blink_bool='' cursor_style=''

	case "${cursor}" in
	blink)
		blink_bool=true
		cursor_style=BlinkingBlock
		;;
	steady)
		blink_bool=false
		cursor_style=SteadyBlock
		;;
	*)
		printf 'unknown cursor mode: %s\n' "${cursor}" >&2
		return 2
		;;
	esac

	install -m 0600 "${source_dir}/shell.rc" "${run_dir}/shell.rc"
	install -m 0600 "${source_dir}/freminal.toml" "${run_dir}/freminal.toml"
	install -m 0600 "${source_dir}/wezterm.lua" "${run_dir}/wezterm.lua"
	install -m 0600 "${source_dir}/ghostty.conf" "${run_dir}/ghostty.conf"
	install -m 0600 "${source_dir}/btop.conf" "${run_dir}/btop.conf"

	parity_replace_token "${run_dir}/shell.rc" PARITY_MARKER "${marker}"
	parity_replace_token "${run_dir}/freminal.toml" CURSOR_BLINK "${blink_bool}"
	parity_replace_token "${run_dir}/wezterm.lua" CURSOR_BLINK_STYLE "${cursor_style}"
	parity_replace_token "${run_dir}/wezterm.lua" SHELL_RC "${run_dir}/shell.rc"
	parity_replace_token "${run_dir}/ghostty.conf" CURSOR_STYLE_BLINK "${blink_bool}"
	parity_replace_token "${run_dir}/ghostty.conf" SHELL_RC "${run_dir}/shell.rc"

	unset PARITY_FORCE_TERMINAL_ROWS PARITY_FORCE_TERMINAL_COLS
}

parity_wait_focused() {
	local address=$1 active
	for _ in {1..50}; do
		active=$(hyprctl activewindow -j | jq -r '.address')
		[[ ${active} == "${address}" ]] && return 0
		sleep 0.1
	done
	printf 'new window %s did not become focused; refusing synthetic input\n' "${address}" >&2
	return 1
}

parity_pty_path() {
	local shell_pid=$1 target
	target=$(readlink "/proc/${shell_pid}/fd/0" 2>/dev/null || true)
	[[ ${target} == /dev/pts/* ]] && printf '%s\n' "${target}" && return 0
	printf 'shell PID %s has no PTY on fd 0\n' "${shell_pid}" >&2
	return 1
}

parity_wait_ready() {
	local ready_file=$1 pid=$2 timeout_seconds=${3:-15}
	local end=$((SECONDS + timeout_seconds))
	while [[ ! -e "${ready_file}" ]]; do
		if ! kill -0 "${pid}" 2>/dev/null; then
			printf 'terminal process %s exited before shell readiness\n' "${pid}" >&2
			return 1
		fi
		if ((SECONDS >= end)); then
			printf 'timed out waiting for shell readiness: %s\n' "${ready_file}" >&2
			return 1
		fi
		sleep 0.1
	done
}

parity_wait_new_window() {
	local baseline_file=$1 expected_class=$2 expected_config=$3 timeout_seconds=${4:-15}
	local address pid class
	local end=$((SECONDS + timeout_seconds))
	while ((SECONDS < end)); do
		while IFS=$'\t' read -r address pid class; do
			if [[ ${class} == "${expected_class}" ]] &&
				! grep -Fxq -- "${address}" "${baseline_file}" &&
				tr '\0' '\n' <"/proc/${pid}/environ" 2>/dev/null |
				grep -Fxq -- "XDG_CONFIG_HOME=${expected_config}"; then
				PARITY_NEW_WINDOW_ADDRESS=${address}
				PARITY_NEW_WINDOW_PID=${pid}
				return 0
			fi
		done < <(hyprctl clients -j | jq -r '.[] | [.address, (.pid | tostring), .class] | @tsv')
		sleep 0.1
	done
	printf 'timed out waiting for a newly mapped Hyprland client\n' >&2
	return 1
}

# Synthetic input must only ever reach the window this run spawned. Called at
# the top of every input-loop iteration: if focus moved (the operator clicked
# away, an abort left the loop running, a notification stole focus) the loop
# stops rather than typing into the user's desktop.
parity_focus_guard() {
	local active
	[[ -n ${PARITY_NEW_WINDOW_ADDRESS} ]] || {
		printf 'no spawned window address recorded; refusing synthetic input\n' >&2
		return 1
	}
	active=$(hyprctl activewindow -j | jq -r '.address') || return 1
	[[ ${active} == "${PARITY_NEW_WINDOW_ADDRESS}" ]] || {
		printf 'focus left spawned window %s (now %s); stopping synthetic input\n' \
			"${PARITY_NEW_WINDOW_ADDRESS}" "${active}" >&2
		return 1
	}
}

parity_type_loop() {
	local seconds=$1
	local end=$((SECONDS + seconds))
	while ((SECONDS < end)); do
		parity_focus_guard || return 1
		wtype -d 25 'parity scripted typing payload' -M ctrl -k u -m ctrl || return 1
		sleep 0.2
	done
}

# Scrollback is Shift+PageUp / Shift+PageDown in all three terminals (Freminal
# default binding, WezTerm and Ghostty defaults; the fixtures bind only
# F6-F9). Plain PageUp/PageDown is forwarded to the shell, which would leave
# the viewport at the bottom and measure nothing.
parity_scroll_loop() {
	local seconds=$1
	local end=$((SECONDS + seconds))
	while ((SECONDS < end)); do
		parity_focus_guard || return 1
		wtype -M shift -k Page_Up -m shift || return 1
		sleep 0.25
		parity_focus_guard || return 1
		wtype -M shift -k Page_Down -m shift || return 1
		sleep 0.25
	done
}

parity_setup_chrome_topology() {
	# Three new tabs, then a 2x2 split in the active (fourth) tab.
	wtype -k F6 -s 200 -k F6 -s 200 -k F6
	sleep 0.5
	wtype -k F7 -s 200 -k F8 -s 200 -k F9 -s 200 -k F8
}

# The shell line typed for sustained-output-marked. The shell, not wtype, turns
# the octal escapes into OSC 133 marks (\033 = ESC, \007 = BEL). Every 25th
# burst idles 0.15 s, longer than Freminal's 100 ms idle tick, so scrollback
# compression engages. The command id is the burst counter, so each burst opens
# and closes its own command block.
parity_marked_command() {
	printf '%s' "n=0; while :; do n=\$((n + 1)); printf '${PARITY_MARKED_PROMPT_FORMAT}' \"\$n\" \"\$n\" \"\$n\"; seq 1 200; printf '${PARITY_MARKED_FINISH_FORMAT}' \"\$n\"; if ((n % 25)); then sleep 0.02; else sleep 0.15; fi; done"
}

# The spinner and status-line workloads are loops of a few lines. Typing a long
# line into the terminal under test through wtype risks dropped or reordered
# keystrokes (and so a broken line that never starts the loop), so each loop is
# written to a script file in the run's isolated HOME and the shell is only
# typed one short command that sources it. The script's first action is to
# create a marker file, so a sample that fails its liveness check can say
# whether the loop never started or started and then exited.
readonly PARITY_WORKLOAD_SCRIPT_NAME='w.bash'
readonly PARITY_WORKLOAD_STARTED_MARKER='workload-started'

# The line typed to start a script-driven workload. HOME is the per-run isolated
# HOME the runner set for the terminal, so `~` is the directory the script was
# written to.
parity_workload_script_command() {
	printf '. ~/%s' "${PARITY_WORKLOAD_SCRIPT_NAME}"
}

# First statement of every workload script.
parity_workload_script_header() {
	printf '%s\n' ": >\"\${HOME}/${PARITY_WORKLOAD_STARTED_MARKER}\""
}

# spinner: one cell rewritten at 10 Hz. A carriage return and a single character
# in turn from `| / - \`, so the screen changes in exactly one cell per update.
parity_spinner_script() {
	parity_workload_script_header
	printf '%s\n' \
		'while :; do' \
		"	for c in '|' / - '\\'; do" \
		"		printf '\\r%s' \"\$c\"" \
		'		sleep 0.1' \
		'	done' \
		'done'
}

# Fixed part of the status-line text. It is padded with dots to 99 characters;
# the one changing character is the final digit, so the line is exactly 100
# characters wide.
readonly PARITY_STATUS_LINE_LABEL='Parity status line:'
readonly PARITY_STATUS_LINE_FIXED_WIDTH=99

# status-line: every 0.5 s save the cursor (ESC 7), move to the last row
# (CSI 999;1 H, which clamps), print the text with a final digit n%10, and
# restore the cursor (ESC 8) -- the way a status line redraws one row while the
# cursor stays elsewhere. The escapes are \x1b hex: a bash printf octal escape
# would swallow the digit that follows (\0337 is one byte).
parity_status_line_script() {
	local pad text
	printf -v pad '%*s' "$((PARITY_STATUS_LINE_FIXED_WIDTH - ${#PARITY_STATUS_LINE_LABEL}))" ''
	text="${PARITY_STATUS_LINE_LABEL}${pad// /.}"
	parity_workload_script_header
	printf '%s\n' \
		'n=0' \
		'while :; do' \
		"	n=\$((n + 1))" \
		"	printf '\\x1b7\\x1b[999;1H%s%d\\x1b8' '${text}' \"\$((n % 10))\"" \
		'	sleep 0.5' \
		'done'
}

# True for the workloads whose loop lives in a script file rather than on the
# typed line.
parity_workload_is_scripted() {
	case "$1" in
	spinner | status-line) return 0 ;;
	*) return 1 ;;
	esac
}

# Write a scripted workload's script into the run's isolated HOME.
parity_write_workload_script() {
	local workload=$1 run_dir=$2
	mkdir -p "${run_dir}/home"
	case "${workload}" in
	spinner) parity_spinner_script >"${run_dir}/home/${PARITY_WORKLOAD_SCRIPT_NAME}" ;;
	status-line) parity_status_line_script >"${run_dir}/home/${PARITY_WORKLOAD_SCRIPT_NAME}" ;;
	*)
		printf 'not a scripted workload: %s\n' "${workload}" >&2
		return 2
		;;
	esac
}

# Fail early, with a clear message, when the shell under test does not see the
# isolated HOME the script was written to (the sourced `~/w.bash` would not
# exist). Reads the shell's initial environment from /proc.
parity_verify_shell_home() {
	local shell_pid=$1 run_dir=$2 home
	home=$(tr '\0' '\n' <"/proc/${shell_pid}/environ" 2>/dev/null |
		sed -n 's/^HOME=//p' | head -n 1)
	if [[ ${home} != "${run_dir}/home" ]]; then
		printf 'shell %s has HOME=%s, expected %s; scripted workloads would not find their script\n' \
			"${shell_pid}" "${home:-<unset>}" "${run_dir}/home" >&2
		return 1
	fi
}

parity_start_workload() {
	local workload=$1 duration=$2 run_dir=$3
	local btop_bin btop_command htop_bin htop_command watch_bin watch_command
	case "${workload}" in
	idle-blink | idle-steady | chrome-blink | chrome-steady | pointer)
		;;
	typing)
		parity_type_loop "${duration}" &
		printf '%s\n' "$!"
		;;
	sparse-row)
		wtype "n=0; while :; do printf '\\rParity sparse row %08d\\033[K' \"\$((++n))\"; sleep 0.05; done" -k Return
		;;
	btop)
		btop_bin=$(parity_btop_bin) || return 1
		# %q quotes for the interactive bash that receives the typed text, so
		# a run directory containing quotes or spaces cannot break the line.
		printf -v btop_command '%q --config %q --force-utf --update 1000' \
			"${btop_bin}" "${run_dir}/btop.conf"
		wtype "${btop_command}" -k Return
		;;
	btop-default)
		btop_bin=$(parity_btop_bin) || return 1
		# 2000 ms is btop's own default update_ms, so this is btop as a user
		# runs it; the `btop` workload above forces 1000 ms instead.
		printf -v btop_command '%q --config %q --force-utf --update 2000' \
			"${btop_bin}" "${run_dir}/btop.conf"
		wtype "${btop_command}" -k Return
		;;
	htop)
		htop_bin=$(parity_htop_bin) || return 1
		# Default refresh delay: no -d. The isolated HOME/XDG directories keep
		# the operator's htoprc out of the run.
		printf -v htop_command '%q' "${htop_bin}"
		wtype "${htop_command}" -k Return
		;;
	watch)
		watch_bin=$(parity_watch_bin) || return 1
		# The output changes on every refresh (date prints nanoseconds).
		printf -v watch_command '%q -n 0.5 date +%%T.%%N' "${watch_bin}"
		wtype "${watch_command}" -k Return
		;;
	spinner | status-line)
		parity_write_workload_script "${workload}" "${run_dir}"
		wtype "$(parity_workload_script_command)" -k Return
		;;
	sustained-output)
		wtype "while :; do seq 1 200; sleep 0.02; done" -k Return
		;;
	sustained-output-marked)
		wtype "$(parity_marked_command)" -k Return
		;;
	sustained-output-varying)
		wtype "n=1; while :; do seq \$n \$((n + 199)); n=\$((n + 200)); sleep 0.02; done" -k Return
		;;
	streaming-output)
		wtype "n=0; while :; do printf 'Parity stream line %08d\\n' \"\$((++n))\"; sleep 0.02; done" -k Return
		;;
	*)
		printf 'unknown workload: %s\n' "${workload}" >&2
		return 2
		;;
	esac
}

parity_descendants_one() {
	local root=$1 child_file child
	printf '%s\n' "${root}"
	child_file="/proc/${root}/task/${root}/children"
	[[ -r "${child_file}" ]] || return 0
	for child in $(<"${child_file}"); do
		parity_descendants_one "${child}"
	done
}

parity_descendants() {
	parity_descendants_one "$1"
}

parity_terminate_tree() {
	local root=$1 expected_start=$2 pid current_start
	local -a pids=() live=()
	[[ -r "/proc/${root}/stat" ]] || return 0
	current_start=$(parity_process_start_time "${root}")
	if [[ ${current_start} != "${expected_start}" ]]; then
		printf 'refusing to signal reused PID %s\n' "${root}" >&2
		return 1
	fi
	mapfile -t pids < <(parity_descendants "${root}" | tac)
	((${#pids[@]} > 0)) || return 0
	live=()
	for pid in "${pids[@]}"; do
		kill -0 "${pid}" 2>/dev/null && live+=("${pid}")
	done
	((${#live[@]} == 0)) || kill -TERM "${live[@]}" 2>/dev/null || true
	for _ in {1..50}; do
		live=()
		for pid in "${pids[@]}"; do
			kill -0 "${pid}" 2>/dev/null && live+=("${pid}")
		done
		((${#live[@]} == 0)) && return 0
		sleep 0.1
	done
	live=()
	for pid in "${pids[@]}"; do
		kill -0 "${pid}" 2>/dev/null && live+=("${pid}")
	done
	((${#live[@]} == 0)) || kill -KILL "${live[@]}" 2>/dev/null || true
}

parity_process_start_time() {
	local pid=$1 stat
	local -a fields=()
	stat=$(<"/proc/${pid}/stat")
	stat=${stat##*) }
	read -ra fields <<<"${stat}"
	printf '%s\n' "${fields[19]}"
}
