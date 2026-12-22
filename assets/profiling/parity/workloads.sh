# shellcheck shell=bash
# Workload definitions shared by the terminal parity runner. Sourced by
# run-matrix.sh (and read by the marked-workload integration test); never
# executed directly.

set -euo pipefail

readonly PARITY_SYSTEM_BASH="/run/current-system/sw/bin/bash"
declare -gx PARITY_NEW_WINDOW_ADDRESS=''
declare -gx PARITY_NEW_WINDOW_PID=''

# OSC 133 byte sequences for the sustained-output-marked workload. The markers
# carry `aid=freminal-<n>`, the identifier freminal's own shell integration
# uses (freminal-common `parse_ftcs_params`), so they stay freminal's own even
# where another integration is running in the pane; WezTerm and Ghostty ignore
# the extra key=value options. These printf formats are the single source of
# truth: a unit test in freminal-terminal-emulator reads this file and replays
# exactly these bytes, so changing them here without updating that test fails
# `cargo test`. `%d` is the per-burst command id.
readonly PARITY_MARKED_PROMPT_FORMAT='\033]133;A;aid=freminal-%d\007Parity prompt>\033]133;B;aid=freminal-%d\007\033]133;C;aid=freminal-%d\007'
readonly PARITY_MARKED_FINISH_FORMAT='\033]133;D;0;aid=freminal-%d\007'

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

# Workloads the `series` command can run: every workload a window can measure on
# its own. `pointer` needs a person moving the mouse and `key-latency` is its own
# command, so neither is listed.
readonly -a PARITY_SERIES_WORKLOADS=(
	idle-blink idle-steady typing sparse-row btop btop-default htop watch scrollback
	spinner status-line throughput throughput-paced-light throughput-paced-heavy
	page-scroll-fast sustained-output
	sustained-output-varying sustained-output-marked streaming-output
	chrome-blink chrome-steady
)

# True when NAME is one of PARITY_SERIES_WORKLOADS.
parity_workload_known() {
	local name=$1 known
	for known in "${PARITY_SERIES_WORKLOADS[@]}"; do
		[[ ${known} == "${name}" ]] && return 0
	done
	return 1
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

# Render every fixture for one window into RUN_DIR. TERMINAL only matters for
# freminal-base, the second Freminal build: it renders the same freminal.toml as
# freminal unless FREMINAL_BASE_CONFIG names another template (for an older build
# that rejects newer keys), which goes through the same token substitution.
parity_render_fixtures() {
	local source_dir=$1 run_dir=$2 terminal=$3 cursor=$4 marker=$5
	local blink_bool='' cursor_style=''
	local freminal_template="${source_dir}/freminal.toml"
	if [[ ${terminal} == freminal-base && -v FREMINAL_BASE_CONFIG ]]; then
		freminal_template=${FREMINAL_BASE_CONFIG}
	fi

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
	install -m 0600 "${freminal_template}" "${run_dir}/freminal.toml"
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

# ---------------------------------------------------------------------------
# Equal PTY grids
#
# Hyprland tiles every window and ignores a terminal's own size request, and
# Freminal has no cells-based size option, so the three terminals otherwise get
# different grids from the same tile. Before a window is measured the runner
# floats only that window and resizes it, by exact pixels, until the PTY grid
# equals the target (PARITY_TARGET_ROWS x PARITY_TARGET_COLS, default 31x124).
# No window rule or global setting is changed.
# ---------------------------------------------------------------------------

# Resize attempts before the sample is failed.
readonly PARITY_GRID_MAX_ATTEMPTS=10
# Hyprland 0.55 and later evaluate `hyprctl dispatch` arguments as Lua; earlier
# versions (and hyprlang configs) take the legacy dispatcher syntax. The first
# dispatch that succeeds records which: lua, legacy, or unknown until then.
PARITY_HYPR_DISPATCH_SYNTAX=unknown

# `equalise` unless PARITY_EQUAL_GRID=0 (`off`).
parity_equal_grid_mode() {
	case "${PARITY_EQUAL_GRID:-1}" in
	1) printf 'equalise\n' ;;
	0) printf 'off\n' ;;
	*)
		printf 'PARITY_EQUAL_GRID must be 1 or 0, not %q\n' "${PARITY_EQUAL_GRID}" >&2
		return 2
		;;
	esac
}

# The target grid as `ROWS COLS`.
parity_target_grid() {
	local rows=${PARITY_TARGET_ROWS:-31} cols=${PARITY_TARGET_COLS:-124}
	if [[ ! ${rows} =~ ^[1-9][0-9]*$ || ! ${cols} =~ ^[1-9][0-9]*$ ]]; then
		printf 'PARITY_TARGET_ROWS and PARITY_TARGET_COLS must be positive integers\n' >&2
		return 2
	fi
	printf '%s %s\n' "${rows}" "${cols}"
}

# The next pixel size to try along one axis (width against columns, height
# against rows). Arguments: the target cell count, then every observation so
# far as PIXELS:CELLS. The cell count is a non-decreasing step function of the
# pixel size, so:
#   - an observation that already hits the target is the answer;
#   - once a size below the target and one above it are both known, bisect;
#   - until then, extrapolate proportionally from the latest observation, which
#     slightly over-estimates the cell size (the window has chrome beyond the
#     grid) and so only has to be right to within a cell or two.
# Fails (status 1) when the bracket has closed without hitting the target, and
# (status 2) when called without observations.
parity_grid_next_px() {
	local target=$1 observation px cells lo=0 hi=0 last_px='' last_cells='' next
	shift
	(($# > 0)) || return 2
	for observation in "$@"; do
		px=${observation%%:*}
		cells=${observation##*:}
		if ((cells == target)); then
			printf '%s\n' "${px}"
			return 0
		fi
		if ((cells < target)); then
			if ((px > lo)); then
				lo=${px}
			fi
		elif ((hi == 0 || px < hi)); then
			hi=${px}
		fi
		last_px=${px}
		last_cells=${cells}
	done
	if ((lo > 0 && hi > 0)); then
		if ((hi - lo <= 1)); then
			return 1
		fi
		printf '%s\n' "$(((lo + hi) / 2))"
		return 0
	fi
	if ((last_cells <= 0)); then
		next=$((last_px * 2))
	else
		next=$(((last_px * target + last_cells / 2) / last_cells))
		if ((next == last_px)); then
			if ((last_cells < target)); then
				next=$((last_px + 1))
			else
				next=$((last_px - 1))
			fi
		fi
	fi
	if ((lo > 0 && next <= lo)); then
		next=$((lo + 1))
	fi
	if ((hi > 0 && next >= hi)); then
		next=$((hi - 1))
	fi
	if ((next < 1)); then
		next=1
	fi
	printf '%s\n' "${next}"
}

# Run one `hyprctl dispatch`: the Lua form first, then the legacy form, and
# remember which worked. Success is the exact reply `ok`. Arguments: the Lua
# expression, the legacy dispatcher name and the legacy argument string (which
# may be empty). Call it directly, not in a command substitution, so the
# remembered syntax survives.
parity_hypr_dispatch() {
	local lua=$1 legacy_name=$2 legacy_args=$3 lua_out='' legacy_out=''
	if [[ ${PARITY_HYPR_DISPATCH_SYNTAX} != legacy ]]; then
		if lua_out=$(hyprctl dispatch "${lua}" 2>&1) && [[ ${lua_out} == ok ]]; then
			PARITY_HYPR_DISPATCH_SYNTAX=lua
			return 0
		fi
	fi
	if [[ ${PARITY_HYPR_DISPATCH_SYNTAX} != lua ]]; then
		if legacy_out=$(hyprctl dispatch "${legacy_name}" ${legacy_args:+"${legacy_args}"} 2>&1) &&
			[[ ${legacy_out} == ok ]]; then
			PARITY_HYPR_DISPATCH_SYNTAX=legacy
			return 0
		fi
	fi
	printf 'hyprctl dispatch failed (syntax %s): lua form -> %s; legacy form (%s %s) -> %s\n' \
		"${PARITY_HYPR_DISPATCH_SYNTAX}" "${lua_out:-<not tried>}" \
		"${legacy_name}" "${legacy_args}" "${legacy_out:-<not tried>}" >&2
	return 1
}

# `WIDTH HEIGHT FLOATING` of a client, from Hyprland's own view of it.
parity_client_state() {
	local state
	state=$(hyprctl clients -j | jq -r --arg address "$1" \
		'.[] | select(.address == $address) | "\(.size[0]) \(.size[1]) \(.floating)"') || return 1
	if [[ -z ${state} ]]; then
		printf 'window %s is not in the Hyprland client list\n' "$1" >&2
		return 1
	fi
	printf '%s\n' "${state}"
}

parity_wait_floating() {
	local address=$1 state w h floating _
	for _ in {1..30}; do
		state=$(parity_client_state "${address}") || return 1
		read -r w h floating <<<"${state}"
		[[ ${floating} == true ]] && return 0
		sleep "${PARITY_GRID_POLL_INTERVAL:-0.1}"
	done
	printf 'window %s did not become floating\n' "${address}" >&2
	return 1
}

# The PTY grid as `ROWS COLS`, read once the terminal has reacted to a resize:
# a short delay (the terminal needs a frame or two to reconfigure and signal
# the shell), then polling until two consecutive reads agree, bounded.
parity_settled_grid() {
	local pty=$1 previous='' current _
	sleep "${PARITY_GRID_SETTLE_DELAY:-0.4}"
	for _ in {1..40}; do
		current=$(stty -F "${pty}" size) || return 1
		if [[ ${current} == "${previous}" ]]; then
			printf '%s\n' "${current}"
			return 0
		fi
		previous=${current}
		sleep "${PARITY_GRID_POLL_INTERVAL:-0.1}"
	done
	printf 'PTY grid of %s did not settle (last read %s)\n' "${pty}" "${current}" >&2
	return 1
}

# Float the window at ADDRESS and resize it to the target grid, recording the
# attempts, the final pixel size and the final grid in RECORD. Does nothing but
# write the record when PARITY_EQUAL_GRID=0. Only this window is touched. Every
# dispatch is preceded by a check that it is the active window, because a
# dispatcher that cannot find its window acts on the active one.
parity_equalise_grid() {
	local address=$1 pty=$2 record=$3
	local mode target target_rows target_cols state w h floating rows cols grid attempt=0
	local history='' line
	local -a observed_w=() observed_h=()
	mode=$(parity_equal_grid_mode) || return 1
	if [[ ${mode} == off ]]; then
		printf 'mode=off\n' >"${record}"
		return 0
	fi
	target=$(parity_target_grid) || return 1
	read -r target_rows target_cols <<<"${target}"
	printf 'mode=equalise\ntarget_grid=%sx%s\n' "${target_rows}" "${target_cols}" >"${record}"

	parity_focus_guard || return 1
	parity_hypr_dispatch \
		"hl.dsp.window.float({ action = \"enable\", window = \"address:${address}\" })" \
		setfloating "address:${address}" || return 1
	parity_wait_floating "${address}" || return 1

	state=$(parity_client_state "${address}") || return 1
	read -r w h floating <<<"${state}"
	grid=$(parity_settled_grid "${pty}") || return 1
	read -r rows cols <<<"${grid}"
	while :; do
		line="attempt ${attempt}: window ${w}x${h} px -> grid ${rows}x${cols} (rows x cols)"
		printf '%s\n' "${line}" >>"${record}"
		history+="${line}"$'\n'
		observed_w+=("${w}:${cols}")
		observed_h+=("${h}:${rows}")
		if ((rows == target_rows && cols == target_cols)); then
			break
		fi
		if ((attempt >= PARITY_GRID_MAX_ATTEMPTS)); then
			printf 'could not reach grid %sx%s after %s resize attempts:\n%s' \
				"${target_rows}" "${target_cols}" "${attempt}" "${history}" >&2
			return 1
		fi
		if ! w=$(parity_grid_next_px "${target_cols}" "${observed_w[@]}") ||
			! h=$(parity_grid_next_px "${target_rows}" "${observed_h[@]}"); then
			printf 'no pixel size gives grid %sx%s (the size bracket closed):\n%s' \
				"${target_rows}" "${target_cols}" "${history}" >&2
			return 1
		fi
		attempt=$((attempt + 1))
		parity_focus_guard || return 1
		parity_hypr_dispatch \
			"hl.dsp.window.resize({ x = ${w}, y = ${h}, relative = false, window = \"address:${address}\" })" \
			resizewindowpixel "exact ${w} ${h},address:${address}" || return 1
		# Hyprland may clamp a request; observe the size it actually applied.
		state=$(parity_client_state "${address}") || return 1
		read -r w h floating <<<"${state}"
		grid=$(parity_settled_grid "${pty}") || return 1
		read -r rows cols <<<"${grid}"
	done

	parity_focus_guard || return 1
	parity_hypr_dispatch \
		"hl.dsp.window.center({ window = \"address:${address}\" })" centerwindow '' || return 1

	# The grid the runner records must be the final one: read it again after
	# the move, and refuse a sample whose grid changed under it.
	grid=$(parity_settled_grid "${pty}") || return 1
	read -r rows cols <<<"${grid}"
	if ((rows != target_rows || cols != target_cols)); then
		printf 'grid changed to %sx%s after reaching %sx%s\n%s' \
			"${rows}" "${cols}" "${target_rows}" "${target_cols}" "${history}" >&2
		return 1
	fi
	state=$(parity_client_state "${address}") || return 1
	read -r w h floating <<<"${state}"
	{
		printf 'dispatch_syntax=%s\n' "${PARITY_HYPR_DISPATCH_SYNTAX}"
		printf 'attempts=%s\n' "${attempt}"
		printf 'final_pixels=%sx%s\n' "${w}" "${h}"
		printf 'final_grid=%sx%s\n' "${rows}" "${cols}"
	} >>"${record}"
}

# ---------------------------------------------------------------------------
# Window geometry records
#
# Each sample records where Hyprland put its window: the monitor (name and
# scale), the workspace, the position and the pixel size, as one tab-separated
# line. What must match the terminal's first sample depends on the grid mode:
# with tiled windows (grid equalisation off) the whole record, since the tile
# fixes the size; with equalised grids only the monitor, its scale and the
# workspace, because the resize loop may legitimately land on a different pixel
# size (any size inside a grid's pixel bracket gives the target grid) and the
# starting size and centring differ. The grid itself is checked separately.
# ---------------------------------------------------------------------------

# Save Hyprland's view of the window at ADDRESS and of the monitors into RUN_DIR.
parity_capture_geometry() {
	local address=$1 run_dir=$2
	hyprctl clients -j | jq --arg address "${address}" \
		'.[] | select(.address == $address)' >"${run_dir}/hyprland-client.json" || return 1
	hyprctl monitors -j >"${run_dir}/hyprland-monitors.json" || return 1
}

# The geometry record of a captured sample:
#   MONITOR_NAME  SCALE  WORKSPACE_ID  X  Y  WIDTH  HEIGHT
# The client's monitor id is resolved to the monitor's name and scale.
parity_geometry_record() {
	local run_dir=$1 record
	record=$(jq -r --slurpfile monitors "${run_dir}/hyprland-monitors.json" '
		. as $client
		| ($monitors[0][] | select(.id == $client.monitor)) as $monitor
		| [$monitor.name, $monitor.scale, $client.workspace.id,
		   $client.at[0], $client.at[1], $client.size[0], $client.size[1]]
		| @tsv' "${run_dir}/hyprland-client.json") || return 1
	if [[ -z ${record} ]]; then
		printf 'no monitor in %s matches the window'\''s monitor\n' \
			"${run_dir}/hyprland-monitors.json" >&2
		return 1
	fi
	printf '%s\n' "${record}"
}

# Decide whether two geometry records of one terminal are comparable. Arguments:
# the grid mode (`equalise` or `off`), the terminal's first record, this
# sample's record, and a label for messages. Status 0 means comparable; in
# `equalise` mode a position or size difference alone prints one `note:` line on
# stdout. Status 1 prints what differed on stderr. Pure: reads nothing else.
parity_geometry_compare() {
	local mode=$1 baseline=$2 current=$3 label=${4:-terminal}
	local -a first now
	if [[ ${baseline} == "${current}" ]]; then
		return 0
	fi
	if [[ ${mode} != equalise ]]; then
		printf 'Hyprland geometry of %s differs from its first sample; refusing incomparable capture\n' \
			"${label}" >&2
		printf 'expected: %s\nactual:   %s\n' "${baseline}" "${current}" >&2
		return 1
	fi
	IFS=$'\t' read -r -a first <<<"${baseline}"
	IFS=$'\t' read -r -a now <<<"${current}"
	if ((${#first[@]} != 7 || ${#now[@]} != 7)); then
		printf 'malformed Hyprland geometry record for %s: expected 7 fields\n' "${label}" >&2
		return 1
	fi
	if [[ ${first[0]} != "${now[0]}" ]]; then
		printf 'Hyprland monitor of %s differs from its first sample (%s, now %s); refusing incomparable capture\n' \
			"${label}" "${first[0]}" "${now[0]}" >&2
		return 1
	fi
	if [[ ${first[1]} != "${now[1]}" ]]; then
		printf 'Hyprland monitor scale of %s differs from its first sample (%s, now %s); refusing incomparable capture\n' \
			"${label}" "${first[1]}" "${now[1]}" >&2
		return 1
	fi
	if [[ ${first[2]} != "${now[2]}" ]]; then
		printf 'Hyprland workspace of %s differs from its first sample (%s, now %s); refusing incomparable capture\n' \
			"${label}" "${first[2]}" "${now[2]}" >&2
		return 1
	fi
	printf 'note: %s window differs from its first sample (at %s,%s size %sx%s, now at %s,%s size %sx%s); same monitor, scale, workspace and target grid, so comparable\n' \
		"${label}" "${first[3]}" "${first[4]}" "${first[5]}" "${first[6]}" \
		"${now[3]}" "${now[4]}" "${now[5]}" "${now[6]}"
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

# The key-latency workload: COUNT single key presses, alternating `a` and
# `BackSpace` so the shell's line never grows and every press changes the screen,
# INTERVAL_MS apart (long enough that each is drawn before the next). The whole
# sequence is ONE wtype invocation (`-k a -s 150 -k BackSpace -s 150 ...`): every
# wtype run creates a virtual keyboard and uploads a keymap fd, and hundreds of
# them fed a compositor client that had stopped reading until the user's own
# processes hit the per-user in-flight fd limit. What is measured does not change:
# key_latency.py anchors on the press events in the terminal's own Wayland log, not
# on when wtype ran. The focus guard runs before the invocation and after it; if
# focus left the spawned window the sequence fails.
parity_latency_keys() {
	local count=$1 interval_ms=$2 index key
	local -a wtype_args=()
	for ((index = 0; index < count; index++)); do
		if ((index % 2 == 0)); then
			key=a
		else
			key=BackSpace
		fi
		wtype_args+=(-k "${key}")
		if ((index < count - 1)); then
			wtype_args+=(-s "${interval_ms}")
		fi
	done
	parity_focus_guard || return 1
	wtype "${wtype_args[@]}" || return 1
	parity_focus_guard || return 1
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

# The page-scroll loop reads its clock through this function, so a test can
# replace the clock outright instead of nudging SECONDS, which also advances in
# real time and would end the loop a batch early whenever a real second boundary
# fell inside it. It stores the reading in the variable named by its argument
# rather than printing it, so the loop does not fork a command substitution for
# every batch.
parity_now_seconds() {
	printf -v "$1" '%s' "${SECONDS}"
}

# page-scroll-fast: continuous scrolling through the preloaded scrollback. Freminal
# binds Shift+Up/Down to line scrolling, but WezTerm and Ghostty have no default
# line-scroll key (checked with `wezterm show-keys` and `ghostty +list-keybinds
# --default`: only Shift+PageUp/PageDown), so the one key pair all three share
# is used at a faster cadence than `scrollback`'s 250 ms: a Shift+PageUp or
# Shift+PageDown every 50 ms, in sweeps of PARITY_PAGE_SCROLL_PAGES (default 40)
# pages up and then the same down, so the view keeps travelling over changing
# content instead of toggling between two screens. The keys go in batches of
# PARITY_PAGE_SCROLL_BATCH (default 20, about a second) per wtype invocation, with
# Shift held across the batch (`-M shift -k Page_Up -s 50 -k Page_Up ... -m shift`),
# because every wtype run creates a virtual keyboard and uploads a keymap fd. The
# focus guard runs before every batch; a batch never runs past the loop's time.
parity_page_scroll_loop() {
	local seconds=$1 pages=${PARITY_PAGE_SCROLL_PAGES:-40} batch_size=${PARITY_PAGE_SCROLL_BATCH:-20}
	local now end key left batch keys_left index
	local -a wtype_args
	parity_now_seconds now
	end=$((now + seconds))
	while parity_now_seconds now && ((now < end)); do
		for key in Page_Up Page_Down; do
			for ((left = pages; left > 0; left -= batch)); do
				parity_now_seconds now
				keys_left=$(((end - now) * 20))
				((keys_left > 0)) || return 0
				batch=$((left < batch_size ? left : batch_size))
				batch=$((batch < keys_left ? batch : keys_left))
				wtype_args=(-M shift)
				for ((index = 0; index < batch; index++)); do
					wtype_args+=(-k "${key}")
					if ((index < batch - 1)); then
						wtype_args+=(-s 50)
					fi
				done
				wtype_args+=(-m shift)
				parity_focus_guard || return 1
				wtype "${wtype_args[@]}" || return 1
			done
		done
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

# Line counter. A workload that does a countable amount of work appends one byte
# to this file, relative to the run's isolated HOME, per fixed chunk of lines;
# the runner reads the file's size at the two ends of the measured interval.
# parity_workload_counter_unit is the one place that says how many lines a byte
# stands for; it prints nothing for a workload with no counter.
readonly PARITY_LINE_COUNTER_NAME=lines
# Lines in one `seq 1 N` chunk of the throughput workload.
readonly PARITY_THROUGHPUT_CHUNK_LINES=100000

parity_workload_counter_unit() {
	case "$1" in
	throughput) printf '%s\n' "${PARITY_THROUGHPUT_CHUNK_LINES}" ;;
	throughput-paced-light | throughput-paced-heavy) parity_paced_block_lines "$1" ;;
	esac
}

# Bytes the terminal reads from the PTY for one counter byte. The workload's own
# output is parity_seq_bytes of the chunk, but the PTY's output processing
# (ONLCR) turns every newline into CR LF, so the terminal reads one extra byte per
# line: the output plus one byte per line. Prints nothing for a workload with no
# counter.
parity_workload_counter_bytes() {
	case "$1" in
	throughput)
		printf '%s\n' "$(($(parity_seq_bytes "${PARITY_THROUGHPUT_CHUNK_LINES}") + PARITY_THROUGHPUT_CHUNK_LINES))"
		;;
	throughput-paced-light | throughput-paced-heavy)
		local block
		block=$(parity_paced_block_lines "$1") || return 1
		printf '%s\n' "$(($(parity_seq_bytes "${block}") + block))"
		;;
	esac
}

# Paced flood workloads. Each tick writes one fixed block of incrementing lines,
# PARITY_PACED_TICK_HZ ticks a second, so the rate is the target lines per second
# below. The rates are about 25% (light) and 60% (heavy) of the slowest
# terminal's unpaced `throughput` ceiling, measured on the maintainer's desktop
# (Ryzen 9 9950X) on 2026-12-13: Ghostty at about 3.16 million lines/s, against
# 3.53 million for WezTerm and 3.70 million for Freminal. Re-measure and reset
# them if the slowest terminal's ceiling moves well away from that.
readonly PARITY_PACED_TICK_HZ=100
readonly PARITY_PACED_LIGHT_LINES_PER_SECOND=800000
readonly PARITY_PACED_HEAVY_LINES_PER_SECOND=1900000
# A paced sample whose achieved line rate is further than this from the target is
# invalid: the terminal could not keep the pace, or the pace slipped.
readonly PARITY_PACED_RATE_TOLERANCE_PERCENT=2

# A paced workload's target rate in lines per second; nothing for any other.
parity_paced_target_rate() {
	case "$1" in
	throughput-paced-light) printf '%s\n' "${PARITY_PACED_LIGHT_LINES_PER_SECOND}" ;;
	throughput-paced-heavy) printf '%s\n' "${PARITY_PACED_HEAVY_LINES_PER_SECOND}" ;;
	esac
}

# Lines in one tick's block: the target rate over the tick rate. Both must divide
# exactly, so the achieved rate really is the target, and the block must have at
# least one line.
parity_paced_block_lines() {
	local rate
	rate=$(parity_paced_target_rate "$1")
	if [[ -z ${rate} ]]; then
		printf 'not a paced workload: %s\n' "$1" >&2
		return 2
	fi
	if ((PARITY_PACED_TICK_HZ < 1 || 1000000 % PARITY_PACED_TICK_HZ != 0)); then
		printf 'PARITY_PACED_TICK_HZ=%s must divide 1000000 so the tick period is whole microseconds\n' \
			"${PARITY_PACED_TICK_HZ}" >&2
		return 1
	fi
	if ((rate < PARITY_PACED_TICK_HZ || rate % PARITY_PACED_TICK_HZ != 0)); then
		printf '%s rate %s lines/s is not a whole number of lines per %s Hz tick\n' \
			"$1" "${rate}" "${PARITY_PACED_TICK_HZ}" >&2
		return 1
	fi
	printf '%s\n' "$((rate / PARITY_PACED_TICK_HZ))"
}

# `ACHIEVED` lines per second (one decimal) for LINES over SECONDS, printed
# always; succeeds only when it is within the tolerance of TARGET. Floating
# point is awk's, not bash's.
parity_paced_rate_check() {
	local target=$1 lines=$2 seconds=$3
	awk -v target="${target}" -v lines="${lines}" -v seconds="${seconds}" \
		-v tolerance="${PARITY_PACED_RATE_TOLERANCE_PERCENT}" '
		BEGIN {
			achieved = lines / seconds
			printf "%.1f\n", achieved
			difference = achieved - target
			if (difference < 0) difference = -difference
			exit (difference * 100 <= target * tolerance) ? 0 : 1
		}'
}

# The counter's size in bytes under the isolated HOME directory HOME_DIR; 0 when
# the workload has not written to it yet.
parity_line_counter_bytes() {
	local file="$1/${PARITY_LINE_COUNTER_NAME}"
	if [[ -e ${file} ]]; then
		stat -c %s -- "${file}"
	else
		printf '0\n'
	fi
}

# `LINES SECONDS` for one measured interval: UNIT lines per counter byte over
# the bytes between BYTES_BEFORE and BYTES_AFTER, and the EPOCHREALTIME
# difference with six decimals. EPOCHREALTIME is `SECONDS<sep>MICROSECONDS`,
# and the separator follows the locale, so both . and , are accepted.
parity_line_figures() {
	local unit=$1 bytes_before=$2 bytes_after=$3 time_before=$4 time_after=$5
	local micros_before micros_after elapsed
	if ((bytes_after < bytes_before)); then
		printf 'line counter shrank (%s -> %s bytes)\n' "${bytes_before}" "${bytes_after}" >&2
		return 1
	fi
	micros_before=${time_before/[.,]/}
	micros_after=${time_after/[.,]/}
	elapsed=$((micros_after - micros_before))
	if ((elapsed <= 0)); then
		printf 'the clock did not advance over the interval (%s -> %s)\n' "${time_before}" "${time_after}" >&2
		return 1
	fi
	printf '%d %d.%06d\n' "$(((bytes_after - bytes_before) * unit))" \
		"$((elapsed / 1000000))" "$((elapsed % 1000000))"
}

# The number of bytes `seq 1 N` writes: every number's digits plus one newline
# each. Pure arithmetic, so it needs no process.
parity_seq_bytes() {
	local n=$1 total=0 low=1 high=9 digits=1
	if [[ ! ${n} =~ ^[0-9]+$ ]]; then
		printf 'parity_seq_bytes needs a non-negative integer, not %q\n' "${n}" >&2
		return 2
	fi
	while ((low <= n)); do
		if ((high > n)); then
			high=${n}
		fi
		total=$((total + (high - low + 1) * (digits + 1)))
		low=$((low * 10))
		high=$((low * 10 - 1))
		digits=$((digits + 1))
	done
	printf '%s\n' "${total}"
}

# throughput: an unthrottled stream of numbers, as fast as the terminal accepts
# them. Output backpressure is the pace, so this measures how the terminal copes
# with a continuous flood rather than a fixed update rate.
#
# After each `seq` the loop appends one byte to the line counter, so the file's
# size counts completed chunks. `printf` is a builtin and the append is a plain
# redirection: the loop forks nothing extra and `seq` still writes straight to
# the terminal, so the write pattern is that of the unthrottled loop.
parity_throughput_script() {
	parity_workload_script_header
	printf '%s\n' \
		"while :; do seq 1 ${PARITY_THROUGHPUT_CHUNK_LINES}; printf . >>\"\${HOME}/${PARITY_LINE_COUNTER_NAME}\"; done"
}

# throughput-paced-light and throughput-paced-heavy: the block of
# parity_paced_block_lines incrementing lines, written PARITY_PACED_TICK_HZ times
# a second on absolute deadlines. The block is built once; each tick is two
# builtins (`printf` of the block, `printf` of the counter byte), and the wait is
# `read -t` on a descriptor nothing ever writes to, so nothing forks per tick. A
# deadline is the start plus a whole number of periods, not the end of the last
# sleep, so a slow tick does not push every later one back, and a loop that is
# behind does not sleep at all: a terminal that cannot keep the pace shows up as
# a low achieved rate rather than as a stretched one.
parity_paced_script() {
	local workload=$1 block period template
	block=$(parity_paced_block_lines "${workload}") || return 1
	period=$((1000000 / PARITY_PACED_TICK_HZ))
	# A quoted here-document keeps every `$` literal; only the three @TOKENS@
	# are filled in. LC_NUMERIC=C comes before the loop so a locale with a comma
	# decimal separator cannot make `read -t` reject the `SECONDS.MICROS` timeout
	# the loop builds.
	IFS= read -r -d '' template <<'TEMPLATE' || :
pace_block=$(seq 1 @BLOCK@; printf x)
pace_block=${pace_block%x}
exec {pace_fd}<> <(:)
LC_NUMERIC=C
pace_next=$((${EPOCHREALTIME/[.,]/} + @PERIOD@))
while :; do
	printf '%s' "${pace_block}"
	printf . >>"${HOME}/@COUNTER@"
	pace_wait=$((pace_next - ${EPOCHREALTIME/[.,]/}))
	if ((pace_wait > 0)); then
		printf -v pace_wait '%d.%06d' $((pace_wait / 1000000)) $((pace_wait % 1000000))
		read -r -t "${pace_wait}" -u "${pace_fd}" || :
	fi
	pace_next=$((pace_next + @PERIOD@))
done
TEMPLATE
	template=${template//@BLOCK@/${block}}
	template=${template//@PERIOD@/${period}}
	template=${template//@COUNTER@/${PARITY_LINE_COUNTER_NAME}}
	parity_workload_script_header
	printf '%s\n' "${template}"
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
	spinner | status-line | throughput | throughput-paced-light | throughput-paced-heavy) return 0 ;;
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
	throughput) parity_throughput_script >"${run_dir}/home/${PARITY_WORKLOAD_SCRIPT_NAME}" ;;
	throughput-paced-light | throughput-paced-heavy)
		parity_paced_script "${workload}" >"${run_dir}/home/${PARITY_WORKLOAD_SCRIPT_NAME}"
		;;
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
	spinner | status-line | throughput | throughput-paced-light | throughput-paced-heavy)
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

# ---------------------------------------------------------------------------
# Unattended-session guards
#
# An unattended run has nobody to notice that the screen locked, a monitor
# blanked or sudo started asking for a password; the measurement would then
# silently record a locked or dark session. Each function below prints one
# problem per line (nothing when healthy) and always succeeds, so the caller
# decides what a problem means. `parity_session_guard` is the one-call form.
# ---------------------------------------------------------------------------

# Programs that draw a lock screen as a separate client. Matched on the
# executable's basename, wrapped (`.name-wrapped`) or not.
readonly -a PARITY_LOCK_CLIENTS=(hyprlock swaylock gtklock waylock i3lock xsecurelock)

# The lock state of the user's session: logind's LockedHint (set by lock
# screens that integrate with logind) and any lock client the user is running
# (for lock screens that do not set the hint). PARITY_PROC_ROOT replaces /proc
# in tests.
parity_session_lock_problems() {
	local sid=${XDG_SESSION_ID:-} hint='' root=${PARITY_PROC_ROOT:-/proc}
	local dir exe base client uid
	if [[ -z ${sid} ]]; then
		sid=$(loginctl show-user "$(id -u)" -p Display --value 2>/dev/null || true)
	fi
	if [[ -n ${sid} ]]; then
		hint=$(loginctl show-session "${sid}" -p LockedHint --value 2>/dev/null || true)
		if [[ ${hint} == yes ]]; then
			printf 'session %s is locked (logind LockedHint=yes)\n' "${sid}"
		fi
	fi
	uid=$(id -u)
	for dir in "${root}"/[0-9]*; do
		[[ -d ${dir} && $(stat -c %u "${dir}" 2>/dev/null) == "${uid}" ]] || continue
		exe=$(readlink "${dir}/exe" 2>/dev/null) || continue
		base=${exe##*/}
		base=${base% (deleted)}
		base=${base#.}
		base=${base%-wrapped}
		for client in "${PARITY_LOCK_CLIENTS[@]}"; do
			if [[ ${base} == "${client}" ]]; then
				printf 'a lock screen is running (%s, pid %s)\n' "${client}" "${dir##*/}"
			fi
		done
	done
	return 0
}

# Every monitor, including inactive ones, must be enabled with DPMS on.
parity_monitor_problems() {
	local json
	if ! json=$(hyprctl monitors all -j 2>/dev/null) || [[ -z ${json} ]]; then
		printf 'hyprctl cannot list the monitors\n'
		return 0
	fi
	jq -r '
		if length == 0 then "hyprctl reports no monitors"
		else .[] | (
			(select(.disabled == true) | "monitor \(.name) is disabled"),
			(select(.dpmsStatus == false) | "monitor \(.name) has DPMS off (the screen is blanked)")
		) end' <<<"${json}" 2>/dev/null || printf 'hyprctl monitors output could not be parsed\n'
	return 0
}

# True for the frame-times pass: PARITY_SCOPE=freminal-only runs only Freminal,
# with no peer terminals and none of the `sudo perf` / GPU collectors.
parity_freminal_only() {
	[[ ${PARITY_SCOPE:-full} == freminal-only ]]
}

# The scheduler collectors run under `sudo perf`, so sudo must not prompt. A
# freminal-only run starts no collector and needs no sudo.
parity_sudo_problems() {
	if parity_freminal_only; then
		return 0
	fi
	if ! sudo -n true >/dev/null 2>&1; then
		printf 'sudo cannot run without a password (sudo -n true failed); the sudo perf collectors would stall\n'
	fi
	return 0
}

# All problems, one per line.
parity_session_problems() {
	parity_session_lock_problems
	parity_monitor_problems
	parity_sudo_problems
}

# Fails, naming every problem on stderr, when an unattended run cannot proceed.
parity_session_guard() {
	local problems line
	problems=$(parity_session_problems)
	if [[ -n ${problems} ]]; then
		printf 'unattended session guard FAILED:\n' >&2
		while IFS= read -r line; do
			printf '  - %s\n' "${line}" >&2
		done <<<"${problems}"
		return 1
	fi
	printf 'unattended session guard passed: session unlocked, every monitor enabled with DPMS on, sudo non-interactive\n'
}

# ---------------------------------------------------------------------------
# Desktop resource guard
#
# Unlike the session guards above, this protects the user's own processes, so it
# runs before every window whether or not the run is unattended. desktop_guard.py
# refuses when the user's in-flight SCM_RIGHTS fds are near the per-user limit
# (PARITY_MAX_INFLIGHT_FDS, default 256), when a client has stopped reading its
# socket (PARITY_MAX_STUCK_QUEUE_BYTES, default 65536; known benign process names
# in PARITY_STUCK_READER_ALLOW), or when an input-sharing or seat-capture tool is
# running (PARITY_ALLOW_INPUT_SHARING=1 accepts the risk). It never stops or
# starts anything.
# ---------------------------------------------------------------------------

PARITY_WORKLOADS_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
readonly PARITY_WORKLOADS_DIR

# Fails, with the reasons on stderr, when the desktop should not be given more
# virtual input devices and windows. Prints one line of numbers when healthy.
parity_resource_guard() {
	python3 "${PARITY_WORKLOADS_DIR}/desktop_guard.py" check
}

# ---------------------------------------------------------------------------
# Session environment
#
# `hyprctl` and every Wayland client find the compositor through three
# environment variables. A shell that was started without them, or that lost
# them part-way (an agent shell, an ssh login, a service), must not decide
# whether a run can go ahead: each one is verified when it is set and derived
# when it is not, and the result is exported so every child process sees it.
# How each value was obtained is kept in PARITY_*_SOURCE for the run's record.
# ---------------------------------------------------------------------------

PARITY_XDG_RUNTIME_DIR_SOURCE=${PARITY_XDG_RUNTIME_DIR_SOURCE:-}
PARITY_WAYLAND_DISPLAY_SOURCE=${PARITY_WAYLAND_DISPLAY_SOURCE:-}
PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE=${PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE:-}
declare -gx PARITY_SESSION_ENV_ERROR=''

# Record and print one failure, return 1.
parity_session_env_fail() {
	PARITY_SESSION_ENV_ERROR=$1
	printf '%s\n' "$1" >&2
	return 1
}

# True when `hyprctl version` succeeds against the instance named by $1.
parity_hyprland_instance_alive() {
	local signature=$1
	if command -v timeout >/dev/null 2>&1; then
		HYPRLAND_INSTANCE_SIGNATURE=${signature} timeout 5 hyprctl version >/dev/null 2>&1
	else
		HYPRLAND_INSTANCE_SIGNATURE=${signature} hyprctl version >/dev/null 2>&1
	fi
}

# The source text to keep for a variable that is already set: an earlier script
# in the same run (capture-steady.sh calling run-matrix.sh) may have derived it,
# and that provenance is the true one.
parity_session_env_source() {
	local prior=$1 verified_as=$2
	if [[ -n ${prior} ]]; then
		printf '%s\n' "${prior}"
	else
		printf '%s\n' "${verified_as}"
	fi
}

# Verify or derive XDG_RUNTIME_DIR, WAYLAND_DISPLAY and HYPRLAND_INSTANCE_SIGNATURE.
# Call it directly (not in a command substitution) so the exports survive.
# PARITY_RUN_USER_ROOT replaces /run/user in tests.
parity_resolve_session_env() {
	local uid base socket entry name list
	local -a candidates=() live=() stale=()
	PARITY_SESSION_ENV_ERROR=
	uid=$(id -u)

	if [[ -n ${XDG_RUNTIME_DIR:-} ]]; then
		[[ -d ${XDG_RUNTIME_DIR} ]] ||
			parity_session_env_fail "XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR} is set but is not a directory" || return 1
		PARITY_XDG_RUNTIME_DIR_SOURCE=$(parity_session_env_source "${PARITY_XDG_RUNTIME_DIR_SOURCE}" 'inherited, verified to be a directory')
	else
		base="${PARITY_RUN_USER_ROOT:-/run/user}/${uid}"
		if [[ -d ${base} && $(stat -c %u "${base}" 2>/dev/null) == "${uid}" ]]; then
			XDG_RUNTIME_DIR=${base}
			PARITY_XDG_RUNTIME_DIR_SOURCE="derived from the user id: ${base} exists and is owned by you"
		else
			parity_session_env_fail "XDG_RUNTIME_DIR is unset and ${base} is not a directory owned by user ${uid}; set XDG_RUNTIME_DIR" || return 1
		fi
	fi
	export XDG_RUNTIME_DIR PARITY_XDG_RUNTIME_DIR_SOURCE

	if [[ -n ${WAYLAND_DISPLAY:-} ]]; then
		socket=${WAYLAND_DISPLAY}
		[[ ${socket} == /* ]] || socket="${XDG_RUNTIME_DIR}/${socket}"
		[[ -S ${socket} ]] ||
			parity_session_env_fail "WAYLAND_DISPLAY=${WAYLAND_DISPLAY} is set but ${socket} is not a socket" || return 1
		PARITY_WAYLAND_DISPLAY_SOURCE=$(parity_session_env_source "${PARITY_WAYLAND_DISPLAY_SOURCE}" 'inherited, verified to be a socket')
	else
		# The compositor's own naming only: wayland-N. Lock files and the sockets
		# other applications keep here (noctalia-wayland-1.sock, ...) do not match.
		for entry in "${XDG_RUNTIME_DIR}"/wayland-*; do
			name=${entry##*/}
			if [[ ${name} =~ ^wayland-[0-9]+$ && -S ${entry} ]]; then
				candidates+=("${name}")
			fi
		done
		if ((${#candidates[@]} != 1)); then
			list=${candidates[*]:-none}
			parity_session_env_fail "WAYLAND_DISPLAY is unset and ${#candidates[@]} wayland-N sockets were found in ${XDG_RUNTIME_DIR} (${list}); set WAYLAND_DISPLAY to the compositor's socket" || return 1
		fi
		WAYLAND_DISPLAY=${candidates[0]}
		PARITY_WAYLAND_DISPLAY_SOURCE="derived: the only wayland-N socket in ${XDG_RUNTIME_DIR}"
	fi
	export WAYLAND_DISPLAY PARITY_WAYLAND_DISPLAY_SOURCE

	command -v hyprctl >/dev/null 2>&1 ||
		parity_session_env_fail 'hyprctl was not found on PATH' || return 1
	if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
		[[ -S "${XDG_RUNTIME_DIR}/hypr/${HYPRLAND_INSTANCE_SIGNATURE}/.socket.sock" ]] ||
			parity_session_env_fail "HYPRLAND_INSTANCE_SIGNATURE=${HYPRLAND_INSTANCE_SIGNATURE} is set but ${XDG_RUNTIME_DIR}/hypr/${HYPRLAND_INSTANCE_SIGNATURE}/.socket.sock is not a socket" || return 1
		parity_hyprland_instance_alive "${HYPRLAND_INSTANCE_SIGNATURE}" ||
			parity_session_env_fail "HYPRLAND_INSTANCE_SIGNATURE=${HYPRLAND_INSTANCE_SIGNATURE} is set but hyprctl cannot reach that instance" || return 1
		PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE=$(parity_session_env_source "${PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE}" 'inherited, verified with hyprctl version')
	else
		for entry in "${XDG_RUNTIME_DIR}"/hypr/*; do
			[[ -d ${entry} ]] || continue
			name=${entry##*/}
			if [[ -S ${entry}/.socket.sock ]] && parity_hyprland_instance_alive "${name}"; then
				live+=("${name}")
			else
				stale+=("${name}")
			fi
		done
		if ((${#live[@]} != 1)); then
			list=${live[*]:-none}
			parity_session_env_fail "HYPRLAND_INSTANCE_SIGNATURE is unset and ${#live[@]} live Hyprland instances were found in ${XDG_RUNTIME_DIR}/hypr (live: ${list}; stale, skipped: ${stale[*]:-none}); set HYPRLAND_INSTANCE_SIGNATURE" || return 1
		fi
		HYPRLAND_INSTANCE_SIGNATURE=${live[0]}
		PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE="derived: the only live instance in ${XDG_RUNTIME_DIR}/hypr, verified with hyprctl version"
	fi
	export HYPRLAND_INSTANCE_SIGNATURE PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE
}

# The resolved values and where each came from, as `key=value` lines.
parity_session_env_report() {
	printf 'xdg_runtime_dir=%s\n' "${XDG_RUNTIME_DIR:-unset}"
	printf 'xdg_runtime_dir_source=%s\n' "${PARITY_XDG_RUNTIME_DIR_SOURCE:-not resolved}"
	printf 'wayland_display=%s\n' "${WAYLAND_DISPLAY:-unset}"
	printf 'wayland_display_source=%s\n' "${PARITY_WAYLAND_DISPLAY_SOURCE:-not resolved}"
	printf 'hyprland_instance_signature=%s\n' "${HYPRLAND_INSTANCE_SIGNATURE:-unset}"
	printf 'hyprland_instance_signature_source=%s\n' "${PARITY_HYPRLAND_INSTANCE_SIGNATURE_SOURCE:-not resolved}"
}
