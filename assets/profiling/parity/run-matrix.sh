#!/usr/bin/env bash
# Reproducible Freminal/WezTerm/Ghostty parity capture driver. A second Freminal
# build (freminal-base) can run beside the first for build-against-build pairs.
#
# The measured terminals launch the NixOS system bash (see workloads.sh); this
# driver itself runs under whatever bash `env` finds.

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
readonly SCRIPT_DIR
# shellcheck source=assets/profiling/parity/workloads.sh
source "${SCRIPT_DIR}/workloads.sh"
# shellcheck source=assets/profiling/parity/pins.sh
source "${SCRIPT_DIR}/pins.sh"

# Peers and workload tools default to the pinned nixpkgs builds in pins.sh. Each
# may be overridden from the environment; the effective paths and their sha256
# go into environment.txt.
readonly WEZTERM_BIN="${WEZTERM_BIN:-${PARITY_WEZTERM_OUT}/bin/wezterm}"
readonly GHOSTTY_BIN="${GHOSTTY_BIN:-${PARITY_GHOSTTY_OUT}/bin/ghostty}"
readonly BTOP_BIN="${BTOP_BIN:-${PARITY_BTOP_OUT}/bin/btop}"
readonly HTOP_BIN="${HTOP_BIN:-${PARITY_HTOP_OUT}/bin/htop}"
readonly WATCH_BIN="${WATCH_BIN:-${PARITY_WATCH_OUT}/bin/watch}"
readonly SCREEN_WARMUP=5
readonly SCREEN_DURATION=20
readonly SCREEN_REPEATS=3
readonly CONFIRM_WARMUP=10
readonly CONFIRM_DURATION=60
readonly CONFIRM_REPEATS=7
# Steady-workload pass: five full-screen workloads that keep changing at their
# own cadence, measured for longer than a screen sample so the cadence averages
# out. PARITY_STEADY_DURATION and PARITY_STEADY_REPEATS shorten it for smoke use.
readonly STEADY_WARMUP=5
readonly STEADY_DEFAULT_DURATION=30
readonly STEADY_DEFAULT_REPEATS=3
readonly -a STEADY_WORKLOADS=(idle-steady btop-default htop watch spinner status-line)
# Keystroke-latency pass (the `latency` command): PARITY_LATENCY_REPEATS windows
# per terminal, each typing PARITY_LATENCY_KEYS single keys PARITY_LATENCY_INTERVAL_MS
# apart. The interval must comfortably exceed one 16 ms frame plus coalescing so
# each key is drawn before the next arrives.
readonly LATENCY_DEFAULT_REPEATS=3
readonly LATENCY_DEFAULT_KEYS=60
readonly LATENCY_DEFAULT_INTERVAL_MS=150
# Seconds to let the last key's frame land before the interval's end offset.
readonly LATENCY_SETTLE_SECONDS=0.5
# Seconds for `perf record` to attach before the first key is typed.
readonly LATENCY_RECORDER_ARM_SECONDS=1
readonly LATENCY_CSV_HEADER='terminal,repeat,key_index,total_ms,render_ms,echo_ms,first_commit_ms'
readonly STEADY_FRAMES_CSV_HEADER='workload,terminal,wall_seconds,toplevel_commits,toplevel_buffer_commits,frame_callbacks,all_commits'
# PCI address of the GPU whose DRM render node and fdinfo the GPU metric reads.
# The value `none` skips every amdgpu_top and DRM-fdinfo step and records the
# GPU metric as unavailable (which still needs PARITY_ALLOW_GPU_UNAVAILABLE=1).
readonly PARITY_GPU_PCI="${PARITY_GPU_PCI:-0000:03:00.0}"
# Substring the Freminal `Active OpenGL renderer` line must contain. Override
# only when measuring on different hardware. The value `any-hardware` accepts
# any renderer that is not a software rasteriser (that check is unconditional).
readonly PARITY_EXPECTED_RENDERER="${PARITY_EXPECTED_RENDERER:-AMD Radeon RX 7900 XTX}"
# Set PARITY_ALLOW_GPU_UNAVAILABLE=1 to record (rather than reject) a sample
# whose process exposes no DRM fdinfo; gpu_gfx_ns is then blank, never zero.
readonly PARITY_ALLOW_GPU_UNAVAILABLE="${PARITY_ALLOW_GPU_UNAVAILABLE:-0}"
readonly SAMPLE_CSV_HEADER='repeat,workload,terminal,wall_seconds,task_clock_ms,user_task_clock_ms,kernel_task_clock_ms,cycles,instructions,context_switches,wakeups,gpu_gfx_ns,grid_rows,grid_cols,gpu_status,exited_tids,lines,lines_wall_seconds,bytes,reader_reads'
readonly THREADS_CSV_HEADER='workload,terminal,repeat,tid,comm,cpu_ms'
# The Freminal PTY reader thread is named `freminal-pty-read-<pane>`; a thread's
# comm is cut to 15 characters, so only this prefix is reliable.
readonly PARITY_READER_COMM_PREFIX='freminal-pty-re'
readonly PARITY_FREMINAL_RUST_LOG='none,freminal::frame_profiling=debug,freminal::live_render_profile=debug,freminal_windowing::frame_profiling=debug,freminal_windowing::gl_context=info,freminal::gpu_timing=debug,freminal_windowing::gpu_timing=debug'
# The frame-times pass adds the per-frame target (it needs a frame-profiling build).
readonly PARITY_FRAMETIMES_RUST_LOG="${PARITY_FREMINAL_RUST_LOG},freminal::frame_times=debug"
# Frame-times pass: one window per workload, freminal only, for
# PARITY_FRAMETIMES_DURATION seconds after PARITY_FRAMETIMES_WARMUP seconds of
# warm-up, repeated PARITY_FRAMETIMES_REPEATS times. PARITY_FRAMETIMES_WORKLOADS
# (space separated) replaces the default list. There is no wheel workload: wtype
# cannot send a pointer axis event, and no tool that can is in the dev shell.
readonly FRAMETIMES_DEFAULT_WARMUP=5
readonly FRAMETIMES_DEFAULT_DURATION=90
readonly FRAMETIMES_DEFAULT_REPEATS=1
readonly -a FRAMETIMES_WORKLOADS=(page-scroll-fast throughput sustained-output-varying btop-default typing)
readonly FRAMETIMES_MANIFEST_HEADER='repeat,workload,log,start_bytes,end_bytes,wall_seconds'
# The RUST_LOG the next freminal window is launched with.
FREMINAL_RUST_LOG=${PARITY_FREMINAL_RUST_LOG}
SAMPLE_WARMUP=${SCREEN_WARMUP}
SAMPLE_DURATION=${SCREEN_DURATION}
SAMPLE_REPEATS=${SCREEN_REPEATS}
# Window geometry is compared per terminal: with equal PTY grids the pixel sizes
# legitimately differ between terminals, so each terminal's samples are compared
# with that terminal's own first sample.
GEOMETRY_BASELINE_FILE=
declare -A GEOMETRY_BASELINE_SEEN=()

declare -a OWNED_PIDS=()
declare -A OWNED_START_TIMES=()
# Background privileged collectors (`sudo perf stat`) and synthetic-input loops
# that cleanup must stop if a run aborts mid-sample.
declare -a COLLECTOR_PIDS=()
declare -A COLLECTOR_START_TIMES=()
INPUT_LOOP_PID=
ASSUME_READY=false
# `unattended` (--unattended) skips every prompt and checks, before each window,
# that the session is still unlocked, awake and sudo-capable; `attended` is the
# default.
ATTENDANCE=attended
# `wayland` adds WAYLAND_DEBUG=1 to the launched terminal's environment (the
# steady frame pass); `none` leaves the environment untouched.
PROTOCOL_LOG_MODE=none
LAUNCHED_PID=
LAUNCHED_SHELL_PID=

usage() {
	printf '%s\n' \
		'usage:' \
		'  run-matrix.sh preflight' \
		'  run-matrix.sh collector-preflight' \
		'  run-matrix.sh smoke TERMINAL CURSOR [--assume-ready]' \
		'  run-matrix.sh profile-smoke [--assume-ready]' \
		'  run-matrix.sh collector-smoke-one TERMINAL [OUTPUT_DIR] [--assume-ready]' \
		'  run-matrix.sh collector-smoke [OUTPUT_DIR] [--assume-ready]' \
		'  run-matrix.sh screen [OUTPUT_DIR] [--assume-ready]' \
		'  run-matrix.sh steady [OUTPUT_DIR] [--assume-ready | --unattended]' \
		'  run-matrix.sh series LABEL OUTPUT_DIR WORKLOAD [WORKLOAD...] [--assume-ready | --unattended]' \
		'  run-matrix.sh latency [OUTPUT_DIR] [--assume-ready | --unattended]' \
		'  run-matrix.sh frametimes [OUTPUT_DIR] [--assume-ready | --unattended]' \
		'  run-matrix.sh session-guard' \
		'  run-matrix.sh pointer-screen [OUTPUT_DIR]' \
		'  run-matrix.sh confirm OUTPUT_DIR WORKLOAD [WORKLOAD...] [--assume-ready]' \
		'' \
		'--unattended implies --assume-ready and aborts the run before any window if the session' \
		'is locked, a monitor is off or disabled, or sudo would prompt; session-guard runs those' \
		'checks once and opens no window.' \
		'' \
		'PARITY_SCOPE=freminal-only (frametimes sets it for its own preflight and guards) needs no' \
		'peer terminal, GPU tool, perf or sudo.' \
		'' \
		'PARITY_TERMINALS (space separated subset of: freminal freminal-base wezterm ghostty;' \
		'default: freminal wezterm ghostty) limits the multi-terminal commands (screen, steady,' \
		'series, latency, confirm, pointer-screen, collector-smoke) to those terminals. Two or' \
		'more terminals, one of them a Freminal build, get a paired summary; one terminal has none.' \
		'preflight and collector-preflight, and the environment record, then leave out the peers' \
		'it does not name: they need not be installed and are recorded as not-selected.' \
		'' \
		'freminal-base is a second Freminal build, launched exactly like freminal from' \
		'FREMINAL_BASE_BIN (required, and checked before any window, when it is selected).' \
		'FREMINAL_BASE_CONFIG optionally names another freminal.toml template for it, for an' \
		'older build that rejects newer keys.' \
		'' \
		'TERMINAL: freminal | freminal-base | wezterm | ghostty' \
		'CURSOR: blink | steady'
}

# Every terminal a run can measure, in the order a repeat rotates through them
# (freminal-base, the second Freminal build, sits after freminal), and the set
# measured when PARITY_TERMINALS is unset. PARITY_TERMINALS selects any subset of
# the known ones; the subset keeps the known order, so the default set and its
# rotation are exactly the three-terminal ones.
readonly -a KNOWN_TERMINALS=(freminal freminal-base wezterm ghostty)
readonly -a DEFAULT_TERMINALS=(freminal wezterm ghostty)
declare -a EFFECTIVE_TERMINALS=("${DEFAULT_TERMINALS[@]}")

# Reject, with status 2, a freminal-base whose inputs are unusable: no binary
# named in FREMINAL_BASE_BIN, a binary that is not executable, or a fixture
# override (FREMINAL_BASE_CONFIG, optional) that is not a file. Run for a selected
# freminal-base before any window or prompt.
parity_check_base_inputs() {
	local bin=${FREMINAL_BASE_BIN:-} config=${FREMINAL_BASE_CONFIG:-}
	if [[ -z ${bin} ]]; then
		printf 'freminal-base is selected but FREMINAL_BASE_BIN is not set\n' >&2
		return 2
	fi
	if [[ ! -x ${bin} || -d ${bin} ]]; then
		printf 'freminal-base is selected but FREMINAL_BASE_BIN is not an executable file: %s\n' "${bin}" >&2
		return 2
	fi
	if [[ -v FREMINAL_BASE_CONFIG && ! -f ${config} ]]; then
		printf 'FREMINAL_BASE_CONFIG is not a file: %s\n' "${config}" >&2
		return 2
	fi
}

# Resolve PARITY_TERMINALS into EFFECTIVE_TERMINALS. Unset means the default set.
# An empty value, an unknown name or a repeated name is rejected (status 2), so
# the caller can stop before any window or prompt; so is a selected freminal-base
# without a usable binary or fixture.
parity_resolve_terminals() {
	local -a requested=() resolved=()
	local name known seen=' '
	if [[ ! -v PARITY_TERMINALS ]]; then
		EFFECTIVE_TERMINALS=("${DEFAULT_TERMINALS[@]}")
		return 0
	fi
	read -r -d '' -a requested <<<"${PARITY_TERMINALS}" || true
	if ((${#requested[@]} == 0)); then
		printf 'PARITY_TERMINALS is empty; name at least one of: %s\n' "${KNOWN_TERMINALS[*]}" >&2
		return 2
	fi
	for name in "${requested[@]}"; do
		if [[ " ${KNOWN_TERMINALS[*]} " != *" ${name} "* ]]; then
			printf 'unknown terminal in PARITY_TERMINALS: %s\nknown: %s\n' "${name}" "${KNOWN_TERMINALS[*]}" >&2
			return 2
		fi
		if [[ ${seen} == *" ${name} "* ]]; then
			printf 'terminal given twice in PARITY_TERMINALS: %s\n' "${name}" >&2
			return 2
		fi
		seen+="${name} "
	done
	for known in "${KNOWN_TERMINALS[@]}"; do
		if [[ ${seen} == *" ${known} "* ]]; then
			resolved+=("${known}")
		fi
	done
	# Checked before the set is assigned, so a rejected value leaves it unchanged.
	if [[ ${seen} == *" freminal-base "* ]]; then
		parity_check_base_inputs || return
	fi
	EFFECTIVE_TERMINALS=("${resolved[@]}")
}

# True when NAME is in the effective set. Before anything resolves PARITY_TERMINALS
# the set is the default three, so freminal-base is not selected.
parity_terminal_selected() {
	[[ " ${EFFECTIVE_TERMINALS[*]} " == *" $1 "* ]]
}

# True when summarize.py has something to pair: two or more terminals, at least
# one of them a Freminal build (every pair is a Freminal build against another
# terminal). One terminal, or two peers alone, have no paired summary.
parity_can_summarise() {
	((${#EFFECTIVE_TERMINALS[@]} >= 2)) &&
		{ parity_terminal_selected freminal || parity_terminal_selected freminal-base; }
}

# True for both Freminal builds. They are launched, checked and logged alike.
parity_is_freminal_build() {
	[[ $1 == freminal || $1 == freminal-base ]]
}

# The stem of a terminal's log files in its run directory. Both Freminal builds
# write freminal.stdout.log and freminal.stderr.log (each in its own run directory),
# which is the name every log reader looks for.
parity_log_stem() {
	if parity_is_freminal_build "$1"; then
		printf 'freminal\n'
	else
		printf '%s\n' "$1"
	fi
}

parity_tree_tids() {
	local root=$1 task
	for task in "/proc/${root}"/task/*; do
		[[ -d ${task} ]] && printf '%s\n' "${task##*/}"
	done
}

# One record per thread of process ROOT, `TID<TAB>COMM<TAB>RUN_NS`: the thread's
# comm and the nanoseconds it has spent on a CPU (the first schedstat field).
# Both come from /proc/PID/task/TID, readable without privilege. PARITY_PROC_ROOT
# replaces /proc, for tests. A thread that exits between the listing and the
# reads is skipped.
parity_thread_snapshot() {
	local root=$1 proc=${PARITY_PROC_ROOT:-/proc} task tid comm run_ns
	for task in "${proc}/${root}"/task/*; do
		[[ -d ${task} ]] || continue
		tid=${task##*/}
		comm='' run_ns=''
		{
			IFS= read -r comm <"${task}/comm" &&
				read -r run_ns _ <"${task}/schedstat"
		} 2>/dev/null || continue
		[[ ${run_ns} =~ ^[0-9]+$ ]] || continue
		# A tab in a comm would break the record; a comm may be set by the process.
		printf '%s\t%s\t%s\n' "${tid}" "${comm//$'\t'/ }" "${run_ns}"
	done
}

# The TID of the one thread in the snapshot FILE whose comm starts with the
# Freminal reader prefix. Fails, saying what it found, unless exactly one does.
parity_reader_tid() {
	local file=$1 tid comm run_ns count=0 found=''
	while IFS=$'\t' read -r tid comm run_ns; do
		if [[ ${comm} == "${PARITY_READER_COMM_PREFIX}"* ]]; then
			count=$((count + 1))
			found=${tid}
		fi
	done <"${file}"
	if ((count != 1)); then
		printf 'expected exactly one thread named %s*, found %s\n' \
			"${PARITY_READER_COMM_PREFIX}" "${count}" >&2
		return 1
	fi
	printf '%s\n' "${found}"
}

# The path of the per-thread CPU CSV that goes with a samples CSV.
parity_threads_csv_path() {
	printf '%s-threads.csv\n' "${1%-samples.csv}"
}

# Write the header of a samples CSV and of its threads CSV.
parity_write_csv_headers() {
	local csv=$1
	printf '%s\n' "${SAMPLE_CSV_HEADER}" >"${csv}"
	printf '%s\n' "${THREADS_CSV_HEADER}" >"$(parity_threads_csv_path "${csv}")"
}

# threads.csv rows for one sample: a row for every thread in both the BEFORE and
# AFTER snapshots (a thread that exited is already counted in exited_tids, and a
# new one invalidates the sample), ordered by TID, CPU in ms with six decimals.
# The comm is always quoted, with an embedded quote doubled.
parity_threads_rows() {
	local repeat=$1 workload=$2 terminal=$3 before=$4 after=$5
	awk -F'\t' -v before="${before}" -v repeat="${repeat}" -v workload="${workload}" -v terminal="${terminal}" '
		FILENAME == before { start[$1] = $3; next }
		$1 in start {
			comm = $2
			gsub(/"/, "\"\"", comm)
			printf "%s,%s,%s,%s,\"%s\",%.6f\n", workload, terminal, repeat, $1, comm, ($3 - start[$1]) / 1000000
		}
	' "${before}" <(sort -t $'\t' -k1,1n "${after}")
}

parity_pid_csv() {
	local root=$1
	printf '%s\n' "${root}"
}

parity_wakeup_filter() {
	local tids_file=$1 tid filter=''
	while read -r tid; do
		if [[ -n ${filter} ]]; then
			filter+=' || '
		fi
		filter+="pid == ${tid}"
	done <"${tids_file}"
	printf '%s\n' "${filter}"
}

parity_drm_gfx_ns() {
	local root=$1 file fd target expected line client gfx key total=0
	local -A seen=()
	expected=$(parity_expected_render_node)
	for file in "/proc/${root}"/fdinfo/*; do
		[[ -r ${file} ]] || continue
		fd=${file##*/}
		target=$(readlink "/proc/${root}/fd/${fd}" 2>/dev/null || true)
		[[ ${target} == "${expected}" ]] || continue
		client='' gfx=''
		while IFS= read -r line; do
			case "${line}" in
			drm-client-id:*) client=${line#*:} ;;
			drm-engine-gfx:*) gfx=${line#*:} ;;
			esac
		done <"${file}"
		client=${client//[[:space:]]/}
		gfx=${gfx//[!0-9]/}
		[[ -n ${client} && -n ${gfx} ]] || continue
		key=${client}
		if [[ -z ${seen[${key}]:-} ]]; then
			seen[${key}]=1
			total=$((total + gfx))
		fi
	done
	# No DRM client with a readable engine counter means the metric does not
	# exist for this process; report that instead of a misleading zero.
	if ((${#seen[@]} == 0)); then
		printf 'no drm-engine-gfx fdinfo for PID %s on %s\n' "${root}" "${expected}" >&2
		return 1
	fi
	printf '%s\n' "${total}"
}

parity_perf_value() {
	local file=$1 event=$2
	awk -F, -v event="${event}" '$3 == event || $3 == event ":u" { gsub(/^[[:space:]]+|[[:space:]]+$/, "", $1); print $1; exit }' "${file}"
}

parity_tree_cpu_ticks() {
	local root=$1 stat
	local -a fields=()
	stat=$(<"/proc/${root}/stat")
	stat=${stat##*) }
	read -ra fields <<<"${stat}"
	printf '%s %s\n' "${fields[11]}" "${fields[12]}"
}

# True unless PARITY_GPU_PCI=none, which disables every GPU collector step.
parity_gpu_enabled() {
	[[ ${PARITY_GPU_PCI} != none ]]
}

parity_expected_render_node() {
	local node
	for node in "/sys/bus/pci/devices/${PARITY_GPU_PCI}/drm"/render*; do
		[[ -e ${node} ]] && printf '/dev/dri/%s\n' "${node##*/}" && return 0
	done
	printf 'no DRM render node for %s\n' "${PARITY_GPU_PCI}" >&2
	return 1
}

parity_verify_process_gpu() {
	local root=$1 expected fd target
	expected=$(parity_expected_render_node)
	for fd in "/proc/${root}"/fd/*; do
		[[ -e ${fd} ]] || continue
		target=$(readlink "${fd}" 2>/dev/null || true)
		[[ ${target} == "${expected}" ]] && return 0
	done
	printf 'terminal GUI process %s has no open fd on %s; GPU metric unavailable\n' \
		"${root}" "${expected}" >&2
	return 1
}

record_metadata() {
	local output_dir=$1 unattended=no
	local freminal_bin=${FREMINAL_BIN:-${PWD}/target/release/freminal}
	if [[ ${ATTENDANCE} == unattended ]]; then
		unattended=yes
	fi
	{
		printf 'captured_at=%s\n' "$(date --iso-8601=seconds)"
		printf 'git_commit=%s\n' "$(git rev-parse HEAD)"
		# The binary is read only when it is measured (or the Freminal-only
		# scope runs), as in the preflight, so a subset without it needs none.
		if parity_terminal_selected freminal || parity_freminal_only; then
			printf 'freminal_bin=%s\n' "$(realpath -m "${freminal_bin}")"
			printf 'freminal_bin_sha256=%s\n' "$(sha256sum "${freminal_bin}" | cut -d' ' -f1)"
		else
			printf 'freminal_bin=not-selected\n'
		fi
		parity_record_base
		printf 'freminal_rust_log=%s\n' "${PARITY_FREMINAL_RUST_LOG}"
		printf 'expected_renderer=%s\n' "${PARITY_EXPECTED_RENDERER}"
		printf 'allow_gpu_unavailable=%s\n' "${PARITY_ALLOW_GPU_UNAVAILABLE}"
		printf 'unattended=%s\n' "${unattended}"
		printf 'terminals=%s\n' "${EFFECTIVE_TERMINALS[*]}"
		parity_session_env_report
		printf 'guard_max_inflight_fds=%s\n' "${PARITY_MAX_INFLIGHT_FDS:-default}"
		printf 'guard_max_stuck_queue_bytes=%s\n' "${PARITY_MAX_STUCK_QUEUE_BYTES:-default}"
		printf 'guard_stuck_reader_allow=%s\n' "${PARITY_STUCK_READER_ALLOW:-}"
		printf 'guard_allow_input_sharing=%s\n' "${PARITY_ALLOW_INPUT_SHARING:-0}"
		printf 'gpu_pci=%s\n' "${PARITY_GPU_PCI}"
		printf 'equal_grid=%s\n' "$(parity_equal_grid_mode)"
		printf 'target_grid_rows_cols=%s\n' "$(parity_target_grid)"
		printf 'nixpkgs_rev=%s\n' "${PARITY_NIXPKGS_REV}"
		parity_record_peer wezterm "${WEZTERM_BIN}"
		parity_record_peer ghostty "${GHOSTTY_BIN}"
		parity_record_tool btop "${BTOP_BIN}"
		parity_record_tool htop "${HTOP_BIN}"
		parity_record_tool watch "${WATCH_BIN}"
		uname -a
		hyprctl version
		if parity_gpu_enabled; then
			hyprctl monitors -j
			amdgpu_top --list
		else
			hyprctl monitors -j || printf 'hyprctl monitors unavailable\n'
			printf 'amdgpu_top skipped (PARITY_GPU_PCI=none)\n'
		fi
		lspci -nnk
	} >"${output_dir}/environment.txt"
}

# Record a peer terminal's path, checksum and version. A terminal outside the
# effective set is never run or read, so a subset run does not need it installed;
# it is recorded as not selected rather than left out, so the file still shows
# that the peer was not measured.
parity_record_peer() {
	local name=$1 bin=$2
	if ! parity_terminal_selected "${name}"; then
		printf '%s_bin=not-selected\n' "${name}"
		return 0
	fi
	printf '%s_bin=%s\n' "${name}" "$(realpath -m "${bin}")"
	printf '%s_bin_sha256=%s\n' "${name}" "$(sha256sum "${bin}" | cut -d' ' -f1)"
	"${bin}" --version
}

# Record the second Freminal build: its binary's path and sha256, and the fixture
# it renders (the shared default, or the override's path and sha256). Like a peer,
# it is recorded as not selected when the effective set leaves it out.
parity_record_base() {
	local config
	if ! parity_terminal_selected freminal-base; then
		printf 'freminal_base_bin=not-selected\n'
		return 0
	fi
	printf 'freminal_base_bin=%s\n' "$(realpath -m "${FREMINAL_BASE_BIN}")"
	printf 'freminal_base_bin_sha256=%s\n' "$(sha256sum "${FREMINAL_BASE_BIN}" | cut -d' ' -f1)"
	if [[ -v FREMINAL_BASE_CONFIG ]]; then
		config=$(realpath -m "${FREMINAL_BASE_CONFIG}")
		printf 'freminal_base_config=%s\n' "${config}"
		printf 'freminal_base_config_sha256=%s\n' "$(sha256sum "${config}" | cut -d' ' -f1)"
	else
		printf 'freminal_base_config=default\n'
	fi
}

# Record a workload tool's effective path and sha256. These tools are only
# needed by some workloads, so a missing one is recorded rather than fatal here;
# the workload preflight is what rejects a run that needs it.
parity_record_tool() {
	local name=$1 bin=$2
	printf '%s_bin=%s\n' "${name}" "$(realpath -m "${bin}")"
	if [[ -x ${bin} ]]; then
		printf '%s_bin_sha256=%s\n' "${name}" "$(sha256sum "${bin}" | cut -d' ' -f1)"
	else
		printf '%s_bin_sha256=unavailable\n' "${name}"
	fi
}

collector_preflight() {
	printf 'Scheduler wakeup collection needs one sudo authentication before any windows spawn.\n'
	sudo -v
	sudo test -r /sys/kernel/tracing/events/sched/sched_wakeup/format
	sudo perf stat -x, -a -e sched:sched_wakeup --filter 'pid == 1' \
		--timeout 100 2>/dev/null
	sudo perf stat -x, -p $$ -e context-switches --timeout 100 2>/dev/null
	perf stat -x, -e task-clock,cycles,instructions -- true \
		>/dev/null 2>&1
	# The reader's read-syscall count is collected for Freminal builds only.
	if parity_terminal_selected freminal || parity_terminal_selected freminal-base; then
		sudo perf stat -x, -t $$ -e syscalls:sys_enter_read \
			--timeout 100 2>/dev/null
	fi
}

collector_overhead_control() {
	local output_dir=$1
	parity_gpu_enabled || return 0
	perf stat -x, -o "${output_dir}/amdgpu-top-overhead.perf.csv" \
		-- amdgpu_top --json --process --no-pc --pci "${PARITY_GPU_PCI}" -s 100ms -n 20 \
		>"${output_dir}/amdgpu-top-overhead.json"
}

capture_collectors() {
	local root=$1 duration=$2 run_dir=$3 workload=$4 terminal=$5
	local pids filter gpu_before='' gpu_after='' gpu_status cpu_before cpu_after perf_pid wake_pid context_pid reader_pid='' reader_tid=''
	local user_before system_before user_after system_after
	local counter_unit counter_bytes lines_figures paced_target paced_achieved paced_lines paced_seconds lines_bytes_before='' lines_time_before='' lines_bytes_after='' lines_time_after=''
	counter_unit=$(parity_workload_counter_unit "${workload}")
	counter_bytes=$(parity_workload_counter_bytes "${workload}")
	printf 'process-tree\n' >"${run_dir}/collector-stage"
	pids=$(parity_pid_csv "${root}")
	parity_tree_tids "${root}" >"${run_dir}/tids-before"
	filter=$(parity_wakeup_filter "${run_dir}/tids-before")
	[[ -n ${pids} && -n ${filter} ]] || {
		printf 'empty process tree for collector root %s\n' "${root}" >&2
		return 1
	}
	printf 'gpu-discovery\n' >"${run_dir}/collector-stage"
	if parity_gpu_enabled; then
		amdgpu_top --json --process --no-pc --pci "${PARITY_GPU_PCI}" -n 1 \
			>"${run_dir}/amdgpu-processes.json"
	fi
	gpu_status=$(<"${run_dir}/gpu-process-status")
	if [[ ${gpu_status} == available ]]; then
		gpu_before=$(parity_drm_gfx_ns "${root}") || {
			printf 'GPU fdinfo vanished for PID %s before the interval\n' "${root}" >&2
			return 1
		}
	fi
	cpu_before=$(parity_tree_cpu_ticks "${root}")
	printf 'counters\n' >"${run_dir}/collector-stage"

	# The reader thread is looked up first, in a snapshot of its own, so the
	# lookup is not part of the interval below.
	if parity_is_freminal_build "${terminal}"; then
		parity_thread_snapshot "${root}" >"${run_dir}/threads-reader"
		reader_tid=$(parity_reader_tid "${run_dir}/threads-reader") || {
			printf 'invalid-reader-thread\n' >"${run_dir}/collector-stage"
			return 1
		}
	fi
	# Each thread's CPU time, the line counter and the clock are read, in this
	# order, immediately before the collectors start and, in the same order,
	# immediately after they return. The same three reads at both ends means the
	# time each takes shifts both ends alike, so the per-thread CPU deltas, the
	# counter's line delta and the measured interval all bracket the same span.
	# That span is slightly wider than perf's own window: it includes the
	# collectors' start-up and teardown.
	parity_thread_snapshot "${root}" >"${run_dir}/threads-before"
	if [[ -n ${counter_unit} ]]; then
		lines_bytes_before=$(parity_line_counter_bytes "${run_dir}/home")
		lines_time_before=${EPOCHREALTIME}
	fi

	perf stat -x, -o "${run_dir}/perf.csv" \
		-e task-clock,cycles,instructions \
		-p "${pids}" --timeout "$((duration * 1000))" &
	perf_pid=$!
	parity_register_collector "${perf_pid}"
	sudo perf stat -x, -p "${root}" -e context-switches \
		--timeout "$((duration * 1000))" 2>"${run_dir}/context-switches.csv" &
	context_pid=$!
	parity_register_collector "${context_pid}"
	sudo perf stat -x, -a -e sched:sched_wakeup --filter "${filter}" \
		--timeout "$((duration * 1000))" 2>"${run_dir}/wakeups.csv" &
	wake_pid=$!
	parity_register_collector "${wake_pid}"
	if [[ -n ${reader_tid} ]]; then
		sudo perf stat -x, -t "${reader_tid}" -e syscalls:sys_enter_read \
			--timeout "$((duration * 1000))" 2>"${run_dir}/reader-reads.csv" &
		reader_pid=$!
		parity_register_collector "${reader_pid}"
	fi

	# Synthetic input starts only now that every counter is armed and every
	# discovery call has finished, so the interval contains the whole workload
	# and none of the setup.
	start_input_loop "${workload}"
	wait "${perf_pid}"
	wait "${context_pid}"
	wait "${wake_pid}"
	if [[ -n ${reader_pid} ]]; then
		wait "${reader_pid}"
	fi
	parity_thread_snapshot "${root}" >"${run_dir}/threads-after"
	if [[ -n ${counter_unit} ]]; then
		lines_bytes_after=$(parity_line_counter_bytes "${run_dir}/home")
		lines_time_after=${EPOCHREALTIME}
	fi
	COLLECTOR_PIDS=()
	COLLECTOR_START_TIMES=()
	finish_input_loop
	parity_tree_tids "${root}" >"${run_dir}/tids-after"
	# Threads that exit mid-capture were in the wakeup filter from the start,
	# and their CPU time folds into the process, so exits are recorded but do
	# not invalidate the sample. A new TID would be missing from the filter.
	if [[ -n $(comm -13 <(sort "${run_dir}/tids-before") <(sort "${run_dir}/tids-after")) ]]; then
		printf 'terminal GUI thread created during capture; sample is invalid\n' >&2
		printf 'invalid-thread-set\n' >"${run_dir}/collector-stage"
		return 1
	fi
	comm -23 <(sort "${run_dir}/tids-before") <(sort "${run_dir}/tids-after") | wc -l \
		>"${run_dir}/exited-tids"
	cpu_after=$(parity_tree_cpu_ticks "${root}")
	if [[ ${gpu_status} == available ]]; then
		gpu_after=$(parity_drm_gfx_ns "${root}") || {
			printf 'GPU fdinfo vanished for PID %s during the interval\n' "${root}" >&2
			return 1
		}
		if ((gpu_after < gpu_before)); then
			printf 'drm-engine-gfx counter went backwards (%s -> %s); sample is invalid\n' \
				"${gpu_before}" "${gpu_after}" >&2
			return 1
		fi
		printf '%s\n' "$((gpu_after - gpu_before))" >"${run_dir}/gpu-gfx-ns"
	else
		# Never a silent zero: an unavailable metric is a blank cell.
		: >"${run_dir}/gpu-gfx-ns"
	fi
	read -r user_before system_before <<<"${cpu_before}"
	read -r user_after system_after <<<"${cpu_after}"
	printf '%s %s\n' "$((user_after - user_before))" "$((system_after - system_before))" \
		>"${run_dir}/cpu-ticks"
	if [[ -n ${counter_unit} ]]; then
		lines_figures=$(parity_line_figures "${counter_unit}" "${lines_bytes_before}" \
			"${lines_bytes_after}" "${lines_time_before}" "${lines_time_after}") || return 1
		printf '%s %s\n' "${lines_figures}" \
			"$(((lines_bytes_after - lines_bytes_before) * counter_bytes))" >"${run_dir}/lines"
		# A paced workload promises a rate; a sample that missed it measured a
		# terminal that could not keep the pace (or a pace that slipped), not the
		# paced load, so it is invalid like any other sample that failed a check.
		paced_target=$(parity_paced_target_rate "${workload}")
		if [[ -n ${paced_target} ]]; then
			read -r paced_lines paced_seconds <<<"${lines_figures}"
			if ! paced_achieved=$(parity_paced_rate_check "${paced_target}" \
				"${paced_lines}" "${paced_seconds}"); then
				printf '%s missed its rate: target %s lines/s, achieved %s lines/s (tolerance %s%%); sample is invalid\n' \
					"${workload}" "${paced_target}" "${paced_achieved}" \
					"${PARITY_PACED_RATE_TOLERANCE_PERCENT}" >&2
				printf 'paced-rate-missed\n' >"${run_dir}/collector-stage"
				return 1
			fi
		fi
	else
		# A workload with no counter has blank line figures, never zero.
		: >"${run_dir}/lines"
	fi
	printf 'complete\n' >"${run_dir}/collector-stage"
}

append_sample_csv() {
	local csv=$1 repeat=$2 workload=$3 terminal=$4 run_dir=$5
	local task_clock user_ticks system_ticks user_clock kernel_clock cycles instructions switches wakeups gpu clock_tick
	local grid_rows grid_cols gpu_status exited_tids lines='' lines_seconds='' bytes='' reader_reads=''
	task_clock=$(parity_perf_value "${run_dir}/perf.csv" task-clock)
	read -r user_ticks system_ticks <"${run_dir}/cpu-ticks"
	clock_tick=$(getconf CLK_TCK)
	user_clock=$(awk -v ticks="${user_ticks}" -v hz="${clock_tick}" 'BEGIN { printf "%.6f", ticks * 1000 / hz }')
	kernel_clock=$(awk -v ticks="${system_ticks}" -v hz="${clock_tick}" 'BEGIN { printf "%.6f", ticks * 1000 / hz }')
	cycles=$(parity_perf_value "${run_dir}/perf.csv" cycles)
	instructions=$(parity_perf_value "${run_dir}/perf.csv" instructions)
	switches=$(parity_perf_value "${run_dir}/context-switches.csv" context-switches)
	wakeups=$(parity_perf_value "${run_dir}/wakeups.csv" sched:sched_wakeup)
	gpu=$(<"${run_dir}/gpu-gfx-ns")
	read -r grid_rows grid_cols <"${run_dir}/grid"
	gpu_status=$(<"${run_dir}/gpu-process-status")
	exited_tids=$(tr -d '[:space:]' <"${run_dir}/exited-tids")
	# Empty for a workload with no line counter, which leaves both cells blank.
	read -r lines lines_seconds bytes <"${run_dir}/lines" || true
	# Only a Freminal build has a reader-thread collector.
	if parity_is_freminal_build "${terminal}"; then
		reader_reads=$(parity_perf_value "${run_dir}/reader-reads.csv" syscalls:sys_enter_read)
	fi
	printf '%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s\n' \
		"${repeat}" "${workload}" "${terminal}" "${SAMPLE_DURATION}" \
		"${task_clock}" "${user_clock}" "${kernel_clock}" "${cycles}" \
		"${instructions}" "${switches}" "${wakeups}" "${gpu}" \
		"${grid_rows}" "${grid_cols}" "${gpu_status}" "${exited_tids}" \
		"${lines}" "${lines_seconds}" "${bytes}" "${reader_reads}" >>"${csv}"
	parity_threads_rows "${repeat}" "${workload}" "${terminal}" \
		"${run_dir}/threads-before" "${run_dir}/threads-after" \
		>>"$(parity_threads_csv_path "${csv}")"
}

parity_register_collector() {
	local pid=$1 start
	start=$(parity_process_start_time "${pid}") || return 0
	COLLECTOR_PIDS+=("${pid}")
	COLLECTOR_START_TIMES[${pid}]=${start}
}

# Stop a background collector this script started. `sudo perf` jobs run as
# root, so an unprivileged TERM can be refused; fall back to a non-interactive
# `sudo kill` (credentials were cached by collector_preflight). PID reuse is
# guarded by the recorded start time.
parity_stop_collector() {
	local pid=$1 expected_start=$2 current_start
	[[ -r "/proc/${pid}/stat" ]] || return 0
	current_start=$(parity_process_start_time "${pid}") || return 0
	[[ ${current_start} == "${expected_start}" ]] || return 0
	kill -TERM "${pid}" 2>/dev/null ||
		sudo -n kill -TERM "${pid}" 2>/dev/null || true
}

# Runs on every exit path. It must never abort part-way: one failed kill must
# not leave later terminals, loops or collectors running.
cleanup() {
	local pid start
	set +e
	for pid in "${COLLECTOR_PIDS[@]}"; do
		parity_stop_collector "${pid}" "${COLLECTOR_START_TIMES[${pid}]:-}"
	done
	for pid in "${OWNED_PIDS[@]}"; do
		start=${OWNED_START_TIMES[${pid}]:-}
		if [[ -n ${start} ]]; then
			parity_terminate_tree "${pid}" "${start}" || true
		fi
	done
	return 0
}
# INT/TERM must end the script, not merely run cleanup and resume the sample
# loop; `exit` fires the EXIT trap, which performs the single cleanup.
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

require_command() {
	command -v "$1" >/dev/null || {
		printf 'missing required command: %s\n' "$1" >&2
		return 1
	}
}

preflight() {
	local command
	local -a commands=(wtype hyprctl python3 jq install stat tac
		paste awk tee realpath date readlink getconf grep cmp tr sha256sum cut)
	parity_require_system_bash
	# A freminal-only run starts no perf collector and reads no GPU or scheduler
	# counter, so it does not need those tools.
	if ! parity_freminal_only; then
		commands+=(perf lspci sudo)
	fi
	for command in "${commands[@]}"; do
		require_command "${command}"
	done
	if parity_gpu_enabled && ! parity_freminal_only; then
		require_command amdgpu_top
	fi
	# Reject a malformed grid setting before any window spawns.
	parity_equal_grid_mode >/dev/null
	parity_target_grid >/dev/null
	# A peer is required only when the run measures it: PARITY_SCOPE=freminal-only
	# measures none, and PARITY_TERMINALS leaves out the ones it does not name.
	if ! parity_freminal_only && parity_terminal_selected wezterm; then
		[[ -x "${WEZTERM_BIN}" ]] || {
			printf 'missing pinned WezTerm: %s\n' "${WEZTERM_BIN}" >&2
			printf 'realise it with: %s\n' "$(parity_pin_build_command "${PARITY_WEZTERM_ATTR}")" >&2
			return 1
		}
	fi
	if ! parity_freminal_only && parity_terminal_selected ghostty; then
		[[ -x "${GHOSTTY_BIN}" ]] || {
			printf 'missing pinned Ghostty: %s\n' "${GHOSTTY_BIN}" >&2
			printf 'realise it with: %s\n' "$(parity_pin_build_command "${PARITY_GHOSTTY_ATTR}")" >&2
			return 1
		}
	fi
	[[ -n "${WAYLAND_DISPLAY:-}" && -n "${XDG_RUNTIME_DIR:-}" ]] || {
		printf 'Wayland session variables are unavailable\n' >&2
		return 1
	}
	if [[ ${LIBGL_ALWAYS_SOFTWARE:-} == 1 ]]; then
		printf 'LIBGL_ALWAYS_SOFTWARE=1; leave the gl-pixel shell before measuring\n' >&2
		return 1
	fi
	# The first Freminal build is needed only when the run launches it; a set that
	# names only freminal-base and peers runs FREMINAL_BASE_BIN instead.
	if { parity_terminal_selected freminal || parity_freminal_only; } &&
		[[ ! -x "${FREMINAL_BIN:-${PWD}/target/release/freminal}" ]]; then
		printf 'Set FREMINAL_BIN or build target/release/freminal before a GUI run.\n' >&2
		printf 'profile-smoke additionally requires a build with --features frame-profiling,gpu-profiling.\n' >&2
		return 1
	fi
	# The steady workloads need tools the other workloads do not; report a
	# missing one here without failing, and let the workload preflight reject a
	# run that actually needs it.
	parity_preflight_tool btop "${BTOP_BIN}" "${PARITY_BTOP_ATTR}"
	parity_preflight_tool htop "${HTOP_BIN}" "${PARITY_HTOP_ATTR}"
	parity_preflight_tool watch "${WATCH_BIN}" "${PARITY_WATCH_ATTR}"
	# The desktop must be in a state to be given windows and virtual input devices.
	parity_resource_guard || return 1
	if ! parity_freminal_only; then
		printf 'Tracefs access is intentionally root-only; measurement capture will request sudo -v.\n'
	fi
	printf 'Preflight passed without spawning a window.\n'
}

parity_preflight_tool() {
	local name=$1 bin=$2 attr=$3
	if [[ -x ${bin} ]]; then
		return 0
	fi
	printf 'note: %s is not executable (%s); workloads that use it will refuse to run.\n' \
		"${name}" "${bin}"
	printf '      realise it with: %s\n' "$(parity_pin_build_command "${attr}")"
}

interaction_notice() {
	local terminal=$1 cursor=$2 workload=${3:-smoke}
	printf '\nThe parity runner is about to spawn one %s window (%s cursor, workload=%s).\n' \
		"${terminal}" "${cursor}" "${workload}"
	printf '%s\n' \
		'Hyprland may place it under the current pointer; startup pointer events are expected' \
		"and discarded during the ${SAMPLE_WARMUP}-second warm-up."
	if [[ ${workload} == pointer ]]; then
		printf '%s\n' 'Interaction required: after warm-up, move the physical pointer continuously over inert terminal content until told to stop.'
	else
		printf '%s\n' 'Interaction required: none. Leave the window focused; do not type, click, resize, or move the pointer over it.'
	fi
	if [[ $(parity_equal_grid_mode) == equalise ]]; then
		printf '%s\n' \
			"The runner floats this one window and resizes it to a $(parity_target_grid | awk '{ print $2 "x" $1 }') grid (columns x rows) before measuring."
	fi
	if [[ ${ASSUME_READY} == false ]]; then
		read -r -p 'Press Enter when the desktop is ready, or Ctrl-C to cancel. '
	fi
}

isolated_env() {
	local run_dir=$1
	shift
	local -a protocol_log_env=()
	if [[ ${PROTOCOL_LOG_MODE} == wayland ]]; then
		protocol_log_env=(WAYLAND_DEBUG=1)
	fi
	env -i \
		HOME="${run_dir}/home" \
		PATH="/run/current-system/sw/bin" \
		USER="${USER}" LOGNAME="${LOGNAME:-${USER}}" \
		LANG=C.UTF-8 LC_ALL=C.UTF-8 \
		SHELL="${PARITY_SYSTEM_BASH}" \
		XDG_CONFIG_HOME="${run_dir}/config" \
		XDG_CACHE_HOME="${run_dir}/cache" \
		XDG_STATE_HOME="${run_dir}/state" \
		XDG_DATA_HOME="${run_dir}/data" \
		XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR}" \
		WAYLAND_DISPLAY="${WAYLAND_DISPLAY}" \
		XDG_SESSION_TYPE="${XDG_SESSION_TYPE:-wayland}" \
		DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-}" \
		DISPLAY="${DISPLAY:-}" \
		LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" \
		PARITY_READY_FILE="${run_dir}/ready" \
		PARITY_SHELL_PID_FILE="${run_dir}/shell-pid" \
		PARITY_GRID_REPORT_FILE="${run_dir}/grid" \
		PARITY_FORCE_TERMINAL_ROWS="${PARITY_FORCE_TERMINAL_ROWS:-}" \
		PARITY_FORCE_TERMINAL_COLS="${PARITY_FORCE_TERMINAL_COLS:-}" \
		"${protocol_log_env[@]}" \
		"$@"
}

launch_terminal() {
	local terminal=$1 cursor=$2 marker=$3 run_dir=$4
	local freminal_bin=${FREMINAL_BIN:-${PWD}/target/release/freminal}
	local pty pid start shell_pid shell_start expected_class expected_exe_root mapped_exe
	local exe_match=tree
	local launcher_pid launcher_start
	# Both Freminal builds run the same way; only the binary (and optionally the
	# fixture template) differs.
	if [[ ${terminal} == freminal-base ]]; then
		parity_check_base_inputs || return
		freminal_bin=${FREMINAL_BASE_BIN}
	fi
	mkdir -p "${run_dir}"/{home,config,cache,state,data}
	hyprctl clients -j | jq -r '.[].address' >"${run_dir}/preexisting-windows"
	parity_render_fixtures "${SCRIPT_DIR}" "${run_dir}" "${terminal}" "${cursor}" "${marker}"
	if parity_is_freminal_build "${terminal}"; then
		# A fresh isolated XDG state otherwise opens the first-run welcome
		# overlay, contaminating every sample. Seed only the persisted onboarding
		# bit; all other application state remains fresh for each run.
		mkdir -p "${run_dir}/state/freminal"
		printf 'first_run_complete = true\n' >"${run_dir}/state/freminal/state.toml"
	fi
	case "${terminal}" in
	freminal | freminal-base)
		# Both builds open a window of class `freminal`. Runs are sequential and
		# the window wait matches the new address and this run's own config root,
		# so a window of the other build is never taken for this one.
		expected_class=freminal
		expected_exe_root=$(realpath -m "${freminal_bin}")
		# A nix package's bin/freminal is a makeWrapper script that execs
		# .freminal-wrapped from the same store path, so the mapped executable
		# is anywhere under that store root. A binary outside the store is
		# its own mapped executable and must match exactly.
		if [[ ${expected_exe_root} =~ ^(/nix/store/[^/]+)/ ]]; then
			expected_exe_root=${BASH_REMATCH[1]}
		else
			exe_match=exact
		fi
		isolated_env "${run_dir}" env RUST_LOG="${FREMINAL_RUST_LOG}" \
			"${freminal_bin}" --config "${run_dir}/freminal.toml" -- \
			"${PARITY_SYSTEM_BASH}" --noprofile --rcfile "${run_dir}/shell.rc" -i \
			>"${run_dir}/freminal.stdout.log" 2>"${run_dir}/freminal.stderr.log" &
		;;
	wezterm)
		expected_class=org.wezfurlong.wezterm
		expected_exe_root=${WEZTERM_BIN%/bin/*}
		isolated_env "${run_dir}" "${WEZTERM_BIN}" --config-file "${run_dir}/wezterm.lua" start --always-new-process \
			2>"${run_dir}/wezterm.stderr.log" &
		;;
	ghostty)
		expected_class=com.mitchellh.ghostty
		expected_exe_root=${GHOSTTY_BIN%/bin/*}
		isolated_env "${run_dir}" "${GHOSTTY_BIN}" --config-default-files=false --config-file="${run_dir}/ghostty.conf" \
			2>"${run_dir}/ghostty.stderr.log" &
		;;
	*)
		printf 'unknown terminal: %s\n' "${terminal}" >&2
		return 2
		;;
	esac
	# Own the launched process before anything that can fail or be
	# interrupted (window wait, readiness wait): an abort in that gap must
	# still tear it down. `$!` here is the background job started above.
	launcher_pid=$!
	if launcher_start=$(parity_process_start_time "${launcher_pid}" 2>/dev/null); then
		OWNED_PIDS+=("${launcher_pid}")
		OWNED_START_TIMES[${launcher_pid}]=${launcher_start}
	fi
	parity_wait_new_window \
		"${run_dir}/preexisting-windows" "${expected_class}" "${run_dir}/config"
	pid=${PARITY_NEW_WINDOW_PID}
	mapped_exe=$(readlink -f "/proc/${pid}/exe")
	if [[ ${exe_match} == exact ]]; then
		[[ ${mapped_exe} == "${expected_exe_root}" ]] || {
			printf 'mapped %s PID %s has unexpected executable %s\n' \
				"${terminal}" "${pid}" "${mapped_exe}" >&2
			return 1
		}
	elif [[ ${mapped_exe} != "${expected_exe_root}"/* ]]; then
		printf 'mapped %s PID %s is outside pinned store path: %s\n' \
			"${terminal}" "${pid}" "${mapped_exe}" >&2
		return 1
	fi
	start=$(parity_process_start_time "${pid}")
	if [[ -z ${OWNED_START_TIMES[${pid}]:-} ]]; then
		OWNED_PIDS+=("${pid}")
	fi
	OWNED_START_TIMES[${pid}]=${start}
	parity_wait_ready "${run_dir}/ready" "${pid}"
	shell_pid=$(<"${run_dir}/shell-pid")
	shell_start=$(parity_process_start_time "${shell_pid}")
	OWNED_START_TIMES[${shell_pid}]=${shell_start}
	if ! parity_descendants_one "${pid}" | grep -Fxq -- "${shell_pid}"; then
		OWNED_PIDS+=("${shell_pid}")
	fi
	parity_wait_focused "${PARITY_NEW_WINDOW_ADDRESS}"
	pty=$(parity_pty_path "${shell_pid}")
	# Float and resize this one window to the target grid before anything is
	# typed and before the grid is read; then insist it still has focus.
	parity_equalise_grid "${PARITY_NEW_WINDOW_ADDRESS}" "${pty}" "${run_dir}/equal-grid.txt"
	parity_wait_focused "${PARITY_NEW_WINDOW_ADDRESS}"
	parity_capture_geometry "${PARITY_NEW_WINDOW_ADDRESS}" "${run_dir}"
	stty -F "${pty}" size >"${run_dir}/grid"
	LAUNCHED_PID=${pid}
	LAUNCHED_SHELL_PID=${shell_pid}
}

verify_grid() {
	local run_dir=$1 grid rows cols target target_rows target_cols
	grid=$(<"${run_dir}/grid")
	read -r rows cols <<<"${grid}"
	if ((rows <= 0 || cols <= 0)); then
		printf 'invalid PTY grid: %s\n' "${grid}" >&2
		return 1
	fi
	if [[ $(parity_equal_grid_mode) == equalise ]]; then
		target=$(parity_target_grid)
		read -r target_rows target_cols <<<"${target}"
		if ((rows != target_rows || cols != target_cols)); then
			printf 'PTY grid %sx%s (rows x cols) is not the target %sx%s; sample is invalid\n' \
				"${rows}" "${cols}" "${target_rows}" "${target_cols}" >&2
			return 1
		fi
	fi
	printf 'Observed PTY grid: %sx%s\n' "${cols}" "${rows}"
}

# After the warm-up the shell's PTY must still have the grid recorded at launch:
# a terminal that re-laid itself out late would otherwise be measured at a size
# the recorded grid does not describe. The chrome workloads open tabs and splits
# on purpose, which resizes the original pane, so they are exempt.
verify_grid_stable() {
	local run_dir=$1 workload=$2 recorded current pty
	case "${workload}" in
	chrome-blink | chrome-steady) return 0 ;;
	esac
	pty=$(parity_pty_path "${LAUNCHED_SHELL_PID}")
	recorded=$(<"${run_dir}/grid")
	current=$(stty -F "${pty}" size)
	if [[ ${current} != "${recorded}" ]]; then
		printf 'PTY grid changed from %s to %s (rows cols) after launch; sample is invalid\n' \
			"${recorded}" "${current}" >&2
		return 1
	fi
}

ensure_external_output() {
	local output_dir=$1
	case "$(realpath -m "${output_dir}")" in
	"${PWD}" | "${PWD}"/*)
		printf 'raw capture output must be outside the repository: %s\n' "${output_dir}" >&2
		return 2
		;;
	esac
}

# Compare a sample's Hyprland geometry with the first sample of the same terminal
# in this series, and reject drift. What must match depends on the grid mode (see
# parity_geometry_compare): the whole record with tiled windows, the monitor, its
# scale and the workspace with equalised grids. Every sample's record is kept in
# its own hyprland-geometry.tsv either way.
verify_series_geometry() {
	local run_dir=$1 terminal=$2 current baseline
	[[ -n ${GEOMETRY_BASELINE_FILE} ]] || return 0
	baseline="${GEOMETRY_BASELINE_FILE%.tsv}-${terminal}.tsv"
	current="${run_dir}/hyprland-geometry.tsv"
	parity_geometry_record "${run_dir}" >"${current}" || return 1
	if [[ -z ${GEOMETRY_BASELINE_SEEN[${terminal}]:-} ]]; then
		cp "${current}" "${baseline}"
		GEOMETRY_BASELINE_SEEN[${terminal}]=1
	else
		parity_geometry_compare "$(parity_equal_grid_mode)" \
			"$(<"${baseline}")" "$(<"${current}")" "${terminal}"
	fi
}

smoke() {
	local terminal=$1 cursor=$2
	interaction_notice "${terminal}" "${cursor}" smoke
	local run_dir pid
	run_dir=$(mktemp -d "${TMPDIR:-/tmp}/freminal-parity-smoke.XXXXXX")
	launch_terminal "${terminal}" "${cursor}" "smoke-${terminal}" "${run_dir}"
	pid=${LAUNCHED_PID}
	sleep "${SAMPLE_WARMUP}"
	verify_grid "${run_dir}"
	if parity_gpu_enabled && parity_verify_process_gpu "${pid}"; then
		printf 'available\n' >"${run_dir}/gpu-process-status"
	else
		printf 'unavailable\n' >"${run_dir}/gpu-process-status"
	fi
	if parity_is_freminal_build "${terminal}"; then
		printf 'Freminal profiling output: %s\n' "${run_dir}/freminal.stdout.log"
	fi
	printf 'Smoke window is correctly sized and will close in 5 seconds.\n'
	sleep 5
	parity_terminate_tree "${pid}" "${OWNED_START_TIMES[${pid}]}"
	if [[ ${LAUNCHED_SHELL_PID} != "${pid}" ]]; then
		parity_terminate_tree \
			"${LAUNCHED_SHELL_PID}" "${OWNED_START_TIMES[${LAUNCHED_SHELL_PID}]}"
	fi
}

profile_smoke() {
	SAMPLE_WARMUP=5
	SAMPLE_DURATION=10
	interaction_notice freminal blink sustained-output
	printf 'FREMINAL_BIN must be built with --features frame-profiling,gpu-profiling: this validation requires the live render-work summary and the terminal and chrome GPU timing flush log lines.\n'
	local run_dir pid output
	run_dir=$(mktemp -d "${TMPDIR:-/tmp}/freminal-parity-profile-smoke.XXXXXX")
	launch_terminal freminal blink profile-smoke "${run_dir}"
	pid=${LAUNCHED_PID}
	parity_start_workload sustained-output "${SAMPLE_DURATION}" "${run_dir}" >/dev/null
	sleep "$((SAMPLE_WARMUP + SAMPLE_DURATION))"
	verify_grid "${run_dir}"
	if parity_gpu_enabled; then
		parity_verify_process_gpu "${pid}"
	fi
	output=$(<"${run_dir}/freminal.stdout.log")
	verify_freminal_renderer "${run_dir}"
	[[ ${output} == *'live render-work profile'* ]] || {
		printf 'profile smoke did not record a live-render summary\n' >&2
		return 1
	}
	[[ ${output} == *'terminal GPU timing flush'* ]] || {
		printf 'profile smoke did not record a terminal GPU timing flush\n' >&2
		return 1
	}
	[[ ${output} == *'chrome and frame GPU timing flush'* ]] || {
		printf 'profile smoke did not record a chrome and frame GPU timing flush\n' >&2
		return 1
	}
	printf 'Profile smoke validated: %s\n' "${run_dir}/freminal.stdout.log"
	parity_terminate_tree "${pid}" "${OWNED_START_TIMES[${pid}]}"
	if [[ ${LAUNCHED_SHELL_PID} != "${pid}" ]]; then
		parity_terminate_tree \
			"${LAUNCHED_SHELL_PID}" "${OWNED_START_TIMES[${LAUNCHED_SHELL_PID}]}"
	fi
}

# Record whether the terminal process exposes DRM fdinfo, and refuse the sample
# when it does not unless PARITY_ALLOW_GPU_UNAVAILABLE=1 explicitly accepts a
# blank GPU cell. A silently-zero GPU column would read as "GPU idle".
record_gpu_status() {
	local pid=$1 run_dir=$2
	if parity_gpu_enabled &&
		parity_verify_process_gpu "${pid}" &&
		parity_drm_gfx_ns "${pid}" >/dev/null; then
		printf 'available\n' >"${run_dir}/gpu-process-status"
		return 0
	fi
	printf 'unavailable\n' >"${run_dir}/gpu-process-status"
	if [[ ${PARITY_ALLOW_GPU_UNAVAILABLE} == 1 ]]; then
		printf 'GPU fdinfo unavailable for PID %s; accepted by PARITY_ALLOW_GPU_UNAVAILABLE=1\n' "${pid}" >&2
		return 0
	fi
	printf 'GPU fdinfo unavailable for PID %s; refusing the sample (set PARITY_ALLOW_GPU_UNAVAILABLE=1 to record a blank GPU cell)\n' "${pid}" >&2
	return 1
}

# Parse the `Active OpenGL renderer` line Freminal logs at context creation
# (ANSI colour codes stripped), reject software rasterisers and any renderer
# other than the expected discrete GPU, and keep the string with the sample.
verify_freminal_renderer() {
	local run_dir=$1 renderer
	renderer=$(awk -F'Active OpenGL renderer: ' \
		'NF > 1 { gsub(/\033\[[0-9;]*m/, "", $2); print $2; exit }' \
		"${run_dir}/freminal.stdout.log")
	if [[ -z ${renderer} ]]; then
		printf 'freminal.stdout.log has no "Active OpenGL renderer" line; cannot prove the GPU\n' >&2
		return 1
	fi
	printf '%s\n' "${renderer}" >"${run_dir}/gl-renderer"
	case "${renderer,,}" in
	*llvmpipe* | *softpipe* | *swrast* | *software*)
		printf 'Freminal is using a software renderer (%s); sample is invalid\n' "${renderer}" >&2
		return 1
		;;
	esac
	if [[ ${PARITY_EXPECTED_RENDERER} != any-hardware &&
		${renderer} != *"${PARITY_EXPECTED_RENDERER}"* ]]; then
		printf 'Freminal renderer %q does not match expected %q\n' \
			"${renderer}" "${PARITY_EXPECTED_RENDERER}" >&2
		return 1
	fi
}

# True when the shell has had a live child (the workload's `btop`, `htop`,
# `watch`, `seq`, or `sleep`) within about two seconds. Shell-driven loops spend nearly all their
# time in `sleep`, so a window this wide cannot miss one by timing alone.
parity_shell_has_child() {
	local shell_pid=$1 file i
	local -a children=()
	file="/proc/${shell_pid}/task/${shell_pid}/children"
	for ((i = 0; i < 40; i++)); do
		if [[ -r ${file} ]]; then
			read -ra children <"${file}" || true
			if ((${#children[@]} > 0)); then
				return 0
			fi
		fi
		sleep 0.05
	done
	return 1
}

# True when the workload's line counter under the isolated HOME directory
# HOME_DIR grows within the same two-second budget parity_shell_has_child gets. A
# paced workload is made of builtins only, so it never has a child process to
# look for; its counter, which it appends to every tick, is the sign of life.
parity_counter_grows() {
	local home_dir=$1 before now i
	before=$(parity_line_counter_bytes "${home_dir}")
	for ((i = 0; i < 40; i++)); do
		now=$(parity_line_counter_bytes "${home_dir}")
		if ((now > before)); then
			return 0
		fi
		sleep 0.05
	done
	return 1
}

# Fail the sample when a shell-driven workload is not actually running. A
# window left at an idle prompt would otherwise be recorded as a "result" for
# the workload (typing into a not-yet-ready shell, a crashed btop, a loop that
# was never entered).
assert_workload_live() {
	local workload=$1 shell_pid=$2 phase=$3 run_dir=${4:-}
	local detail=''
	case "${workload}" in
	throughput-paced-light | throughput-paced-heavy)
		if [[ -z ${run_dir} ]]; then
			printf 'workload %s needs its run directory to be checked for liveness\n' "${workload}" >&2
			return 1
		fi
		parity_counter_grows "${run_dir}/home" || {
			if [[ -e "${run_dir}/home/${PARITY_WORKLOAD_STARTED_MARKER}" ]]; then
				detail='; loop started, then stopped'
			else
				detail='; loop never started'
			fi
			printf 'workload %s is not running %s (its line counter did not grow%s); sample is invalid\n' \
				"${workload}" "${phase}" "${detail}" >&2
			return 1
		}
		;;
	sparse-row | btop | btop-default | htop | watch | spinner | status-line | throughput | \
		sustained-output | sustained-output-varying | sustained-output-marked | streaming-output)
		parity_shell_has_child "${shell_pid}" || {
			# A scripted workload writes a marker as its first action, which
			# separates "never started" (the sourcing line failed or was not
			# received) from "started, then exited".
			if parity_workload_is_scripted "${workload}" && [[ -n ${run_dir} ]]; then
				if [[ -e "${run_dir}/home/${PARITY_WORKLOAD_STARTED_MARKER}" ]]; then
					detail='; loop started, then exited'
				else
					detail='; loop never started'
				fi
			fi
			printf 'workload %s is not running %s (shell %s has no live child%s); sample is invalid\n' \
				"${workload}" "${phase}" "${shell_pid}" "${detail}" >&2
			return 1
		}
		;;
	esac
}

# Start the synthetic-input loops. Called after the collectors are armed (see
# capture_collectors). The loop PID is recorded for cleanup, and the loop
# itself stops when focus leaves the spawned window.
start_input_loop() {
	local workload=$1 start
	INPUT_LOOP_PID=
	case "${workload}" in
	typing)
		parity_type_loop "${SAMPLE_DURATION}" &
		;;
	scrollback)
		parity_scroll_loop "${SAMPLE_DURATION}" &
		;;
	page-scroll-fast)
		parity_page_scroll_loop "${SAMPLE_DURATION}" &
		;;
	*)
		return 0
		;;
	esac
	INPUT_LOOP_PID=$!
	if start=$(parity_process_start_time "${INPUT_LOOP_PID}" 2>/dev/null); then
		OWNED_PIDS+=("${INPUT_LOOP_PID}")
		OWNED_START_TIMES[${INPUT_LOOP_PID}]=${start}
	fi
	# The loop must still be alive and focused shortly after it starts;
	# otherwise the interval would be recorded with no input at all.
	sleep 0.5
	kill -0 "${INPUT_LOOP_PID}" 2>/dev/null || {
		printf 'input loop for %s exited immediately; sample is invalid\n' "${workload}" >&2
		finish_input_loop || true
		return 1
	}
}

# Wait for the input loop and fail the sample if it stopped for any reason
# other than reaching its deadline (focus lost, wtype failure).
finish_input_loop() {
	local pid=${INPUT_LOOP_PID} status=0
	[[ -n ${pid} ]] || return 0
	INPUT_LOOP_PID=
	wait "${pid}" || status=$?
	unset 'OWNED_START_TIMES[${pid}]'
	if ((status != 0)); then
		printf 'synthetic input loop %s ended abnormally (status %s); sample is invalid\n' \
			"${pid}" "${status}" >&2
		return 1
	fi
}

cursor_for_workload() {
	case "$1" in
	# The steady workloads run with a steady cursor: a blinking cursor adds a
	# frame at the blink rate in every terminal, which would confound frames per
	# application update. btop and htop hide the cursor anyway.
	idle-steady | chrome-steady | btop-default | htop | watch | spinner | status-line | key-latency | \
		throughput | throughput-paced-light | throughput-paced-heavy | page-scroll-fast)
		printf 'steady\n'
		;;
	*) printf 'blink\n' ;;
	esac
}

prepare_workload_before_warmup() {
	local workload=$1 run_dir=$2
	# Everything below types into the spawned window; never into another one.
	case "${workload}" in
	idle-blink | idle-steady | key-latency | pointer) ;;
	*) parity_focus_guard ;;
	esac
	if parity_workload_is_scripted "${workload}"; then
		parity_verify_shell_home "${LAUNCHED_SHELL_PID}" "${run_dir}"
	fi
	case "${workload}" in
	chrome-blink | chrome-steady)
		parity_setup_chrome_topology
		;;
	btop | btop-default | htop | watch | spinner | status-line | throughput | sparse-row | \
		throughput-paced-light | throughput-paced-heavy | \
		sustained-output | sustained-output-varying | sustained-output-marked | streaming-output)
		parity_start_workload "${workload}" "${SAMPLE_DURATION}" "${run_dir}" >/dev/null
		;;
	scrollback)
		wtype 'seq 1 10000' -k Return
		;;
	page-scroll-fast)
		wtype 'seq 1 20000' -k Return
		;;
	esac
}

start_workload_after_warmup() {
	local workload=$1 run_dir=$2
	case "${workload}" in
	pointer)
		printf '%s\n' \
			'Pointer capture is ready.' \
			"Move the physical pointer continuously over inert terminal content for ${SAMPLE_DURATION} seconds."
		read -r -p 'Press Enter to start the pointer interval. '
		;;
	esac
}

# Before every window, attended or not: the desktop's own processes must not be
# near a fault the harness could tip over (see parity_resource_guard), then, for an
# unattended run, the session guard below. Failing here ends the run through the
# normal cleanup path before another virtual input device or window is created.
window_guards() {
	local terminal=$1 workload=$2
	if ! parity_resource_guard >/dev/null; then
		printf 'aborting before the %s window for workload %s: the desktop is not in a state to be given more windows and virtual input devices\n' \
			"${terminal}" "${workload}" >&2
		return 1
	fi
	unattended_window_guard "${terminal}" "${workload}"
}

# Before every window of an unattended run: the session must still be unlocked,
# awake and sudo-capable. Nothing is running yet at this point, so failing here
# ends the run through the normal cleanup path with no half-measured window.
unattended_window_guard() {
	local terminal=$1 workload=$2
	[[ ${ATTENDANCE} == unattended ]] || return 0
	if ! parity_session_guard >/dev/null; then
		printf 'aborting before the %s window for workload %s: the session changed during an unattended run\n' \
			"${terminal}" "${workload}" >&2
		return 1
	fi
}

capture_one() {
	local output_dir=$1 repeat=$2 workload=$3 terminal=$4 csv=$5
	local cursor run_dir pid
	window_guards "${terminal}" "${workload}" || return 1
	cursor=$(cursor_for_workload "${workload}")
	interaction_notice "${terminal}" "${cursor}" "${workload}"
	run_dir="${output_dir}/raw/${workload}/repeat-${repeat}/${terminal}"
	mkdir -p "${run_dir}"
	launch_terminal "${terminal}" "${cursor}" "${workload}-${repeat}-${terminal}" "${run_dir}"
	pid=${LAUNCHED_PID}
	verify_series_geometry "${run_dir}" "${terminal}"
	prepare_workload_before_warmup "${workload}" "${run_dir}"
	sleep "${SAMPLE_WARMUP}"
	verify_grid "${run_dir}"
	verify_grid_stable "${run_dir}" "${workload}"
	record_gpu_status "${pid}" "${run_dir}"
	if parity_is_freminal_build "${terminal}"; then
		verify_freminal_renderer "${run_dir}"
	fi
	assert_workload_live "${workload}" "${LAUNCHED_SHELL_PID}" "before the capture interval" "${run_dir}"
	start_workload_after_warmup "${workload}" "${run_dir}"
	capture_collectors "${pid}" "${SAMPLE_DURATION}" "${run_dir}" "${workload}" "${terminal}"
	assert_workload_live "${workload}" "${LAUNCHED_SHELL_PID}" "at the end of the capture interval" "${run_dir}"
	append_sample_csv "${csv}" "${repeat}" "${workload}" "${terminal}" "${run_dir}"
	parity_terminate_tree "${pid}" "${OWNED_START_TIMES[${pid}]}"
	if [[ ${LAUNCHED_SHELL_PID} != "${pid}" ]]; then
		parity_terminate_tree \
			"${LAUNCHED_SHELL_PID}" "${OWNED_START_TIMES[${LAUNCHED_SHELL_PID}]}"
	fi
}

matrix_output_dir() {
	local arg
	for arg in "$@"; do
		if [[ ${arg} != --assume-ready && ${arg} != --unattended ]]; then
			printf '%s\n' "${arg}"
			return 0
		fi
	done
	printf '%s/freminal-parity-%(%Y%m%d-%H%M%S)T\n' "${TMPDIR:-/tmp}" -1
}

# Ask once before a whole pass; every later window then runs without a prompt.
authorize_matrix() {
	if [[ ${ASSUME_READY} == false ]]; then
		read -r -p 'Press Enter to authorize the complete matrix, or Ctrl-C to cancel. '
		ASSUME_READY=true
	fi
}

# Run the CPU/counter capture for every workload x terminal x repeat and leave
# the samples in ${output_dir}/${label}-samples.csv. Summarising is the caller's
# job: run_series does the paired-delta summary, run_steady adds the frame table.
run_series_capture() {
	local label=$1 output_dir=$2
	shift 2
	local -a workloads=("$@")
	local csv repeat workload terminal offset index window_count seconds
	parity_resolve_terminals || return
	ensure_external_output "${output_dir}"
	for workload in "${workloads[@]}"; do
		# Fail before any window spawns rather than mid-series.
		parity_workload_preflight "${workload}"
	done
	mkdir -p "${output_dir}/raw"
	GEOMETRY_BASELINE_FILE="${output_dir}/${label}-hyprland-geometry.tsv"
	GEOMETRY_BASELINE_SEEN=()
	csv="${output_dir}/${label}-samples.csv"
	parity_write_csv_headers "${csv}"

	window_count=$((SAMPLE_REPEATS * ${#workloads[@]} * ${#EFFECTIVE_TERMINALS[@]}))
	seconds=$((window_count * (SAMPLE_WARMUP + SAMPLE_DURATION)))
	printf '%s\n' \
		"This ${label} pass spawns ${window_count} sequential windows and takes about $((seconds / 60)) minutes." \
		'All non-pointer windows must remain focused and untouched.' \
		"Pointer runs pause after warm-up and request ${SAMPLE_DURATION} seconds of physical movement."
	authorize_matrix

	collector_preflight
	record_metadata "${output_dir}"
	collector_overhead_control "${output_dir}"
	local -a terminals=("${EFFECTIVE_TERMINALS[@]}")
	for ((repeat = 1; repeat <= SAMPLE_REPEATS; repeat++)); do
		offset=$(((repeat - 1) % ${#terminals[@]}))
		for workload in "${workloads[@]}"; do
			for ((index = 0; index < ${#terminals[@]}; index++)); do
				terminal=${terminals[$(((index + offset) % ${#terminals[@]}))]}
				capture_one "${output_dir}" "${repeat}" "${workload}" "${terminal}" "${csv}"
			done
		done
	done
}

# Sets threads_args (declared by the caller) to the summarize.py option that
# reads the threads CSV beside the samples CSV, or leaves it empty when there is
# none.
parity_threads_summary_args() {
	local threads_csv
	threads_csv=$(parity_threads_csv_path "$1")
	if [[ -f ${threads_csv} ]]; then
		threads_args=(--threads "${threads_csv}")
	fi
}

# A set summarize.py cannot pair (a single terminal, or peers alone) gets no
# summary; say so and name the raw CSV(s) the numbers are in.
parity_subset_notice() {
	printf 'PARITY_TERMINALS=%s has no paired summary (summarize.py needs two or more terminals, one of them a Freminal build). Raw results: %s %s\n' \
		"${EFFECTIVE_TERMINALS[*]}" "$*" "$(parity_threads_csv_path "$1")"
}

run_series() {
	local label=$1 output_dir=$2
	shift 2
	local -a threads_args=()
	parity_resolve_terminals || return
	run_series_capture "${label}" "${output_dir}" "$@"
	parity_threads_summary_args "${output_dir}/${label}-samples.csv"
	if parity_can_summarise; then
		python3 "${SCRIPT_DIR}/summarize.py" --expected-repeats "${SAMPLE_REPEATS}" \
			--terminals "${EFFECTIVE_TERMINALS[*]}" \
			"${threads_args[@]}" \
			"${output_dir}/${label}-samples.csv" |
			tee "${output_dir}/${label}-summary.txt"
	else
		parity_subset_notice "${output_dir}/${label}-samples.csv"
	fi
	printf 'Parity raw results: %s\n' "${output_dir}"
}

run_screen() {
	local output_dir
	output_dir=$(matrix_output_dir "$@")
	SAMPLE_WARMUP=${SCREEN_WARMUP}
	SAMPLE_DURATION=${SCREEN_DURATION}
	SAMPLE_REPEATS=${SCREEN_REPEATS}
	run_series screen "${output_dir}" \
		idle-blink idle-steady typing sparse-row btop scrollback sustained-output \
		sustained-output-marked streaming-output chrome-blink chrome-steady
}

# Size of a log file in bytes; the frame pass cuts the WAYLAND_DEBUG stream at
# these offsets so the counted window excludes warm-up and teardown.
parity_log_size() {
	stat -c %s "$1"
}

# Launch one terminal for a protocol-logged pass and take it to the start of
# its measurement interval: guard, launch, geometry check, workload preparation,
# warm-up, grid and renderer checks, workload liveness. The terminal's stderr log
# holds the Wayland protocol trace. Leaves FRAME_PID, FRAME_RUN_DIR and FRAME_LOG
# for the caller; frame_window_close tears the window down.
FRAME_PID=
FRAME_RUN_DIR=
FRAME_LOG=
frame_window_open() {
	local run_dir=$1 workload=$2 terminal=$3 marker=$4 phase=$5 cursor
	window_guards "${terminal}" "${workload}" || return 1
	cursor=$(cursor_for_workload "${workload}")
	interaction_notice "${terminal}" "${cursor}" "${workload}"
	mkdir -p "${run_dir}"
	launch_terminal "${terminal}" "${cursor}" "${marker}" "${run_dir}"
	FRAME_PID=${LAUNCHED_PID}
	FRAME_RUN_DIR=${run_dir}
	FRAME_LOG="${run_dir}/$(parity_log_stem "${terminal}").stderr.log"
	verify_series_geometry "${run_dir}" "${terminal}"
	prepare_workload_before_warmup "${workload}" "${run_dir}"
	sleep "${SAMPLE_WARMUP}"
	verify_grid "${run_dir}"
	verify_grid_stable "${run_dir}" "${workload}"
	if parity_is_freminal_build "${terminal}"; then
		verify_freminal_renderer "${run_dir}"
	fi
	assert_workload_live "${workload}" "${LAUNCHED_SHELL_PID}" "before the ${phase}" "${run_dir}"
}

frame_window_close() {
	parity_terminate_tree "${FRAME_PID}" "${OWNED_START_TIMES[${FRAME_PID}]}"
	if [[ ${LAUNCHED_SHELL_PID} != "${FRAME_PID}" ]]; then
		parity_terminate_tree \
			"${LAUNCHED_SHELL_PID}" "${OWNED_START_TIMES[${LAUNCHED_SHELL_PID}]}"
	fi
}

# One frame-pass sample: same launch, warm-up and liveness checks as capture_one,
# but no perf/sudo collectors (WAYLAND_DEBUG logging costs CPU, so this pass
# records protocol activity only). wayland_frames.py counts the interval between
# two byte offsets of the stderr log.
capture_frames_one() {
	local output_dir=$1 workload=$2 terminal=$3 frames_csv=$4
	local start_bytes end_bytes start_time end_time wall counts
	frame_window_open "${output_dir}/raw-frames/${workload}/${terminal}" \
		"${workload}" "${terminal}" "${workload}-frames-${terminal}" 'frame interval' || return 1
	start_bytes=$(parity_log_size "${FRAME_LOG}")
	start_time=$(date +%s.%N)
	# A workload driven by synthetic input (typing, scrolling) types for the whole
	# interval and the loop's end is the interval's end; the others just wait.
	start_input_loop "${workload}"
	if [[ -n ${INPUT_LOOP_PID} ]]; then
		finish_input_loop
	else
		sleep "${SAMPLE_DURATION}"
	fi
	end_bytes=$(parity_log_size "${FRAME_LOG}")
	end_time=$(date +%s.%N)
	assert_workload_live "${workload}" "${LAUNCHED_SHELL_PID}" "at the end of the frame interval" "${FRAME_RUN_DIR}"
	wall=$(awk -v a="${start_time}" -v b="${end_time}" 'BEGIN { printf "%.3f", b - a }')
	counts=$(python3 "${SCRIPT_DIR}/wayland_frames.py" "${FRAME_LOG}" "${start_bytes}" "${end_bytes}")
	printf '%s\n' "${counts}" >"${FRAME_RUN_DIR}/frame-counts"
	printf '%s,%s,%s,%s\n' "${workload}" "${terminal}" "${wall}" "${counts}" >>"${frames_csv}"
	frame_window_close
}

# Frame pass: one repeat of every steady workload x terminal, each launched with
# WAYLAND_DEBUG=1 in its environment and nothing else changed.
run_steady_frames() {
	local output_dir=$1 frames_csv=$2
	shift 2
	local workload terminal
	parity_resolve_terminals || return
	printf '%s\n' "${STEADY_FRAMES_CSV_HEADER}" >"${frames_csv}"
	PROTOCOL_LOG_MODE=wayland
	for workload in "$@"; do
		for terminal in "${EFFECTIVE_TERMINALS[@]}"; do
			capture_frames_one "${output_dir}" "${workload}" "${terminal}" "${frames_csv}"
		done
	done
	PROTOCOL_LOG_MODE=none
}

# Two passes over WORKLOADS for LABEL: DURATION-second samples repeated REPEATS
# times with the perf/sudo collectors (LABEL-samples.csv), then one frame-count
# pass with WAYLAND_DEBUG=1 (LABEL-frames.csv), then the combined summary
# (LABEL-summary.txt). `steady` and `series` are both this.
run_measured_series() {
	local label=$1 output_dir=$2 duration=$3 repeats=$4
	shift 4
	local frames_csv window_count seconds
	local -a threads_args=()
	parity_resolve_terminals || return
	SAMPLE_WARMUP=${STEADY_WARMUP}
	SAMPLE_DURATION=${duration}
	SAMPLE_REPEATS=${repeats}
	frames_csv="${output_dir}/${label}-frames.csv"
	window_count=$(($# * ${#EFFECTIVE_TERMINALS[@]} * (repeats + 1)))
	seconds=$((window_count * (SAMPLE_WARMUP + SAMPLE_DURATION)))
	printf '%s\n' \
		"The ${label} run is two passes: ${repeats} CPU repeat(s), then one frame-count pass." \
		"Together they spawn ${window_count} sequential windows and take about $((seconds / 60)) minutes."
	run_series_capture "${label}" "${output_dir}" "$@"
	run_steady_frames "${output_dir}" "${frames_csv}" "$@"
	parity_threads_summary_args "${output_dir}/${label}-samples.csv"
	if parity_can_summarise; then
		python3 "${SCRIPT_DIR}/summarize.py" --expected-repeats "${SAMPLE_REPEATS}" \
			--terminals "${EFFECTIVE_TERMINALS[*]}" \
			"${threads_args[@]}" \
			--frames "${frames_csv}" "${output_dir}/${label}-samples.csv" |
			tee "${output_dir}/${label}-summary.txt"
	else
		parity_subset_notice "${output_dir}/${label}-samples.csv" "${frames_csv}"
	fi
	printf 'Parity raw results: %s\n' "${output_dir}"
}

run_steady() {
	local output_dir duration repeats
	output_dir=$(matrix_output_dir "$@")
	duration=${PARITY_STEADY_DURATION:-${STEADY_DEFAULT_DURATION}}
	repeats=${PARITY_STEADY_REPEATS:-${STEADY_DEFAULT_REPEATS}}
	[[ ${duration} =~ ^[1-9][0-9]*$ && ${repeats} =~ ^[1-9][0-9]*$ ]] || {
		printf 'PARITY_STEADY_DURATION and PARITY_STEADY_REPEATS must be positive integers\n' >&2
		return 2
	}
	run_measured_series steady "${output_dir}" "${duration}" "${repeats}" "${STEADY_WORKLOADS[@]}"
}

# `series LABEL OUTPUT_DIR WORKLOAD...`: the steady pass over any workloads the
# runner knows. Everything is checked before the first window opens.
run_custom_series() {
	local label output_dir duration repeats arg workload
	local -a workloads=() chosen=()
	for arg in "$@"; do
		[[ ${arg} == --assume-ready || ${arg} == --unattended ]] && continue
		if [[ -z ${label:-} ]]; then
			label=${arg}
		elif [[ -z ${output_dir:-} ]]; then
			output_dir=${arg}
		else
			workloads+=("${arg}")
		fi
	done
	if [[ -z ${label:-} || -z ${output_dir:-} || ${#workloads[@]} -eq 0 ]]; then
		printf 'usage: run-matrix.sh series LABEL OUTPUT_DIR WORKLOAD [WORKLOAD...] [--assume-ready | --unattended]\n' >&2
		return 2
	fi
	if [[ ! ${label} =~ ^[a-z0-9][a-z0-9_-]*$ ]]; then
		printf 'series LABEL must be lowercase letters, digits, - or _ (it names the output files): %s\n' "${label}" >&2
		return 2
	fi
	for workload in "${workloads[@]}"; do
		if ! parity_workload_known "${workload}"; then
			printf 'unknown workload for series: %s\nknown: %s\n' "${workload}" "${PARITY_SERIES_WORKLOADS[*]}" >&2
			return 2
		fi
		if [[ " ${chosen[*]:-} " == *" ${workload} "* ]]; then
			printf 'workload given twice: %s\n' "${workload}" >&2
			return 2
		fi
		chosen+=("${workload}")
	done
	duration=${PARITY_SERIES_DURATION:-${STEADY_DEFAULT_DURATION}}
	repeats=${PARITY_SERIES_REPEATS:-${STEADY_DEFAULT_REPEATS}}
	[[ ${duration} =~ ^[1-9][0-9]*$ && ${repeats} =~ ^[1-9][0-9]*$ ]] || {
		printf 'PARITY_SERIES_DURATION and PARITY_SERIES_REPEATS must be positive integers\n' >&2
		return 2
	}
	run_measured_series "${label}" "${output_dir}" "${duration}" "${repeats}" "${workloads[@]}"
}

# The reads the terminal process makes of its PTY are the echo's arrival. perf
# cannot stamp tracepoint events with CLOCK_REALTIME, so they are recorded on
# CLOCK_MONOTONIC and key_latency.py maps them onto the log's clock with the
# clock samples taken around the typing. Echoes are 1 byte (`a`) or 3-4 (the
# BackSpace redraw); eventfd and timerfd reads return 8 and are excluded, and
# Wayland traffic is recvmsg, not read.
LATENCY_PERF_RECORD=(perf record -k CLOCK_MONOTONIC -e syscalls:sys_exit_read --filter 'ret > 0 && ret < 8')
LATENCY_RECORDER_PID=

# Before any window: sudo works and perf can record that tracepoint on that clock.
latency_preflight() {
	local output_dir=$1 probe
	probe="${output_dir}/reads-preflight.data"
	sudo -v
	if ! sudo -n "${LATENCY_PERF_RECORD[@]}" -o "${probe}" -- true >/dev/null 2>&1; then
		printf 'sudo perf record of syscalls:sys_exit_read on CLOCK_MONOTONIC failed; the echo arrival cannot be recorded\n' >&2
		return 1
	fi
	sudo -n rm -f "${probe}"
}

# Start recording every thread of the terminal process (PID) into RUN_DIR/reads.data
# and give perf a moment to attach. Registered as a collector so an abort stops it.
latency_recorder_start() {
	local run_dir=$1 pid=$2
	sudo -n "${LATENCY_PERF_RECORD[@]}" -p "${pid}" -o "${run_dir}/reads.data" \
		2>"${run_dir}/reads.perf.log" &
	LATENCY_RECORDER_PID=$!
	parity_register_collector "${LATENCY_RECORDER_PID}"
	sleep "${LATENCY_RECORDER_ARM_SECONDS}"
	kill -0 "${LATENCY_RECORDER_PID}" 2>/dev/null || {
		printf 'perf record exited before the keys were typed: %s\n' "$(<"${run_dir}/reads.perf.log")" >&2
		return 1
	}
}

# Stop the recorder and turn its data into text (RUN_DIR/reads.txt).
latency_recorder_stop() {
	local run_dir=$1
	parity_stop_collector "${LATENCY_RECORDER_PID}" "${COLLECTOR_START_TIMES[${LATENCY_RECORDER_PID}]:-}"
	wait "${LATENCY_RECORDER_PID}" || true
	COLLECTOR_PIDS=()
	COLLECTOR_START_TIMES=()
	LATENCY_RECORDER_PID=
	# `tee` writes the file as the invoking user; the data file itself is root's.
	if ! sudo -n perf script -i "${run_dir}/reads.data" -F comm,tid,time,event,trace \
		2>"${run_dir}/reads.script.log" | tee "${run_dir}/reads.txt" >/dev/null; then
		printf 'perf script failed: %s\n' "$(<"${run_dir}/reads.script.log")" >&2
		return 1
	fi
}

# One `mono_us,real_us` line: the offset between the clocks perf and the log use.
latency_clock_sample() {
	python3 "${SCRIPT_DIR}/key_latency.py" --clock-sample >>"$1"
}

# One latency window: record the PTY reads while the keys are typed, then turn the
# stderr log's key presses and toplevel buffer commits and those reads into one
# `terminal,repeat,key_index,total_ms,render_ms,echo_ms,first_commit_ms` row per
# key. key_latency.py fails the window unless exactly the keys typed were seen.
capture_latency_one() {
	local output_dir=$1 repeat=$2 terminal=$3 csv=$4 keys=$5 interval_ms=$6
	local start_bytes end_bytes rows index fields clock
	frame_window_open "${output_dir}/raw-latency/repeat-${repeat}/${terminal}" \
		key-latency "${terminal}" "key-latency-${repeat}-${terminal}" 'key sequence' || return 1
	clock="${FRAME_RUN_DIR}/clock-samples"
	: >"${clock}"
	latency_recorder_start "${FRAME_RUN_DIR}" "${FRAME_PID}" || return 1
	start_bytes=$(parity_log_size "${FRAME_LOG}")
	latency_clock_sample "${clock}"
	parity_latency_keys "${keys}" "${interval_ms}" || return 1
	sleep "${LATENCY_SETTLE_SECONDS}"
	latency_clock_sample "${clock}"
	end_bytes=$(parity_log_size "${FRAME_LOG}")
	latency_recorder_stop "${FRAME_RUN_DIR}" || return 1
	rows=$(python3 "${SCRIPT_DIR}/key_latency.py" "${FRAME_LOG}" "${start_bytes}" "${end_bytes}" \
		--expect "${keys}" --reads "${FRAME_RUN_DIR}/reads.txt" --clock "${clock}") ||
		return 1
	printf '%s\n' "${rows}" >"${FRAME_RUN_DIR}/key-latency-rows"
	while IFS=, read -r index fields; do
		printf '%s,%s,%s,%s\n' "${terminal}" "${repeat}" "${index}" "${fields}" >>"${csv}"
	done <<<"${rows}"
	frame_window_close
}

# Keystroke latency: PARITY_LATENCY_REPEATS windows per terminal in rotating
# order, each launched with WAYLAND_DEBUG=1 and the steady pass's grid
# equalisation, each typing PARITY_LATENCY_KEYS single keys into the fixture
# shell's prompt, spaced PARITY_LATENCY_INTERVAL_MS apart.
run_latency() {
	local output_dir repeats keys interval_ms csv repeat index terminal offset window_count seconds
	parity_resolve_terminals || return
	output_dir=$(matrix_output_dir "$@")
	repeats=${PARITY_LATENCY_REPEATS:-${LATENCY_DEFAULT_REPEATS}}
	keys=${PARITY_LATENCY_KEYS:-${LATENCY_DEFAULT_KEYS}}
	interval_ms=${PARITY_LATENCY_INTERVAL_MS:-${LATENCY_DEFAULT_INTERVAL_MS}}
	[[ ${repeats} =~ ^[1-9][0-9]*$ && ${keys} =~ ^[1-9][0-9]*$ && ${interval_ms} =~ ^[1-9][0-9]*$ ]] || {
		printf 'PARITY_LATENCY_REPEATS, PARITY_LATENCY_KEYS and PARITY_LATENCY_INTERVAL_MS must be positive integers\n' >&2
		return 2
	}
	ensure_external_output "${output_dir}"
	mkdir -p "${output_dir}/raw-latency"
	SAMPLE_WARMUP=${STEADY_WARMUP}
	SAMPLE_DURATION=$((keys * interval_ms / 1000 + 1))
	SAMPLE_REPEATS=${repeats}
	GEOMETRY_BASELINE_FILE="${output_dir}/latency-hyprland-geometry.tsv"
	GEOMETRY_BASELINE_SEEN=()
	csv="${output_dir}/latency-samples.csv"
	printf '%s\n' "${LATENCY_CSV_HEADER}" >"${csv}"
	window_count=$((repeats * ${#EFFECTIVE_TERMINALS[@]}))
	seconds=$((window_count * (SAMPLE_WARMUP + SAMPLE_DURATION + 5)))
	printf '%s\n' \
		"The latency pass spawns ${window_count} sequential windows (${repeats} per terminal), each typing ${keys} keys ${interval_ms} ms apart, and takes about $((seconds / 60 + 1)) minutes." \
		'All windows must remain focused and untouched.'
	authorize_matrix
	latency_preflight "${output_dir}"
	record_metadata "${output_dir}"
	local -a terminals=("${EFFECTIVE_TERMINALS[@]}")
	PROTOCOL_LOG_MODE=wayland
	for ((repeat = 1; repeat <= repeats; repeat++)); do
		offset=$(((repeat - 1) % ${#terminals[@]}))
		for ((index = 0; index < ${#terminals[@]}; index++)); do
			terminal=${terminals[$(((index + offset) % ${#terminals[@]}))]}
			capture_latency_one "${output_dir}" "${repeat}" "${terminal}" "${csv}" "${keys}" "${interval_ms}"
		done
	done
	PROTOCOL_LOG_MODE=none
	python3 "${SCRIPT_DIR}/key_latency.py" --summary "${csv}" | tee "${output_dir}/latency-summary.txt"
	printf 'Parity raw results: %s\n' "${output_dir}"
}

# One frame-times sample: freminal only, the same launch, warm-up and liveness
# checks as the frame pass, no perf/sudo collectors and no Wayland protocol log
# (neither belongs in a pass whose subject is the GUI thread's own frame time).
# The measured interval is the byte range of freminal's stdout log written between
# the end of warm-up and the end of the workload; frame_times.py reads that range.
capture_frametimes_one() {
	local output_dir=$1 repeat=$2 workload=$3 manifest=$4
	local log start_bytes end_bytes start_time end_time wall
	frame_window_open "${output_dir}/raw-frametimes/${workload}/repeat-${repeat}" \
		"${workload}" freminal "${workload}-frametimes-${repeat}" 'frame-times interval' || return 1
	log="${FRAME_RUN_DIR}/freminal.stdout.log"
	start_bytes=$(parity_log_size "${log}")
	start_time=$(date +%s.%N)
	# A workload driven by synthetic input (typing, paging) runs for the whole
	# interval and the loop's end is the interval's end; the others just wait.
	start_input_loop "${workload}"
	if [[ -n ${INPUT_LOOP_PID} ]]; then
		finish_input_loop
	else
		sleep "${SAMPLE_DURATION}"
	fi
	end_bytes=$(parity_log_size "${log}")
	end_time=$(date +%s.%N)
	assert_workload_live "${workload}" "${LAUNCHED_SHELL_PID}" "at the end of the frame-times interval" "${FRAME_RUN_DIR}"
	wall=$(awk -v a="${start_time}" -v b="${end_time}" 'BEGIN { printf "%.3f", b - a }')
	printf '%s,%s,%s,%s,%s,%s\n' "${repeat}" "${workload}" "${log}" "${start_bytes}" "${end_bytes}" "${wall}" >>"${manifest}"
	frame_window_close
}

# Frame times: freminal only, PARITY_FRAMETIMES_REPEATS passes over the workloads,
# each in its own window. Needs a freminal built with `--features frame-profiling`;
# without it the log has no frame_times lines and the report refuses the run.
run_frametimes() {
	local output_dir warmup duration repeats repeat workload manifest window_count seconds
	local -a workloads=()
	export PARITY_SCOPE=freminal-only
	output_dir=$(matrix_output_dir "$@")
	warmup=${PARITY_FRAMETIMES_WARMUP:-${FRAMETIMES_DEFAULT_WARMUP}}
	duration=${PARITY_FRAMETIMES_DURATION:-${FRAMETIMES_DEFAULT_DURATION}}
	repeats=${PARITY_FRAMETIMES_REPEATS:-${FRAMETIMES_DEFAULT_REPEATS}}
	[[ ${warmup} =~ ^[1-9][0-9]*$ && ${duration} =~ ^[1-9][0-9]*$ && ${repeats} =~ ^[1-9][0-9]*$ ]] || {
		printf 'PARITY_FRAMETIMES_WARMUP, PARITY_FRAMETIMES_DURATION and PARITY_FRAMETIMES_REPEATS must be positive integers\n' >&2
		return 2
	}
	if [[ -n ${PARITY_FRAMETIMES_WORKLOADS:-} ]]; then
		read -ra workloads <<<"${PARITY_FRAMETIMES_WORKLOADS}"
	else
		workloads=("${FRAMETIMES_WORKLOADS[@]}")
	fi
	((${#workloads[@]} > 0)) || {
		printf 'PARITY_FRAMETIMES_WORKLOADS names no workload\n' >&2
		return 2
	}
	for workload in "${workloads[@]}"; do
		parity_workload_known "${workload}" || {
			printf 'unknown workload for frametimes: %s\nknown: %s\n' "${workload}" "${PARITY_SERIES_WORKLOADS[*]}" >&2
			return 2
		}
		# Fail before any window spawns rather than mid-run.
		parity_workload_preflight "${workload}"
	done
	ensure_external_output "${output_dir}"
	mkdir -p "${output_dir}/raw-frametimes"
	SAMPLE_WARMUP=${warmup}
	SAMPLE_DURATION=${duration}
	SAMPLE_REPEATS=${repeats}
	FREMINAL_RUST_LOG=${PARITY_FRAMETIMES_RUST_LOG}
	GEOMETRY_BASELINE_FILE="${output_dir}/frametimes-hyprland-geometry.tsv"
	GEOMETRY_BASELINE_SEEN=()
	manifest="${output_dir}/frametimes-intervals.csv"
	printf '%s\n' "${FRAMETIMES_MANIFEST_HEADER}" >"${manifest}"
	{
		printf 'workloads=%s\n' "${workloads[*]}"
		printf 'warmup_seconds=%s\nduration_seconds=%s\nrepeats=%s\n' "${warmup}" "${duration}" "${repeats}"
		printf 'rust_log=%s\n' "${FREMINAL_RUST_LOG}"
		printf 'equal_grid=%s\ntarget_grid_rows_cols=%s\n' "$(parity_equal_grid_mode)" "$(parity_target_grid)"
		printf 'wheel_workload=not available (wtype sends no pointer axis events)\n'
	} >"${output_dir}/frametimes-config.txt"
	window_count=$((repeats * ${#workloads[@]}))
	seconds=$((window_count * (warmup + duration + 15)))
	printf '%s\n' \
		"The frame-times pass spawns ${window_count} sequential freminal windows and takes about $((seconds / 60 + 1)) minutes." \
		'Every window must remain focused and untouched.'
	authorize_matrix
	for ((repeat = 1; repeat <= repeats; repeat++)); do
		for workload in "${workloads[@]}"; do
			capture_frametimes_one "${output_dir}" "${repeat}" "${workload}" "${manifest}"
		done
	done
	python3 "${SCRIPT_DIR}/frame_times.py" report --manifest "${manifest}" \
		--csv-dir "${output_dir}/frame-times" | tee "${output_dir}/frame-times-summary.txt"
	printf 'Frame-times raw results: %s\n' "${output_dir}"
}

run_pointer_screen() {
	local output_dir
	output_dir=$(matrix_output_dir "$@")
	SAMPLE_WARMUP=${SCREEN_WARMUP}
	SAMPLE_DURATION=${SCREEN_DURATION}
	SAMPLE_REPEATS=${SCREEN_REPEATS}
	run_series pointer-screen "${output_dir}" pointer
}

run_collector_smoke() {
	local output_dir
	output_dir=$(matrix_output_dir "$@")
	SAMPLE_WARMUP=5
	SAMPLE_DURATION=10
	SAMPLE_REPEATS=1
	run_series collector-smoke "${output_dir}" idle-blink
}

run_collector_smoke_one() {
	local terminal=$1
	shift
	local output_dir csv
	output_dir=$(matrix_output_dir "$@")
	ensure_external_output "${output_dir}"
	mkdir -p "${output_dir}/raw"
	GEOMETRY_BASELINE_FILE="${output_dir}/collector-smoke-one-hyprland-geometry.tsv"
	GEOMETRY_BASELINE_SEEN=()
	csv="${output_dir}/collector-smoke-one-samples.csv"
	parity_write_csv_headers "${csv}"
	SAMPLE_WARMUP=5
	SAMPLE_DURATION=10
	SAMPLE_REPEATS=1
	collector_preflight
	capture_one "${output_dir}" 1 idle-blink "${terminal}" "${csv}"
}

run_confirmation() {
	local output_dir=$1
	shift
	local -a workloads=()
	local arg
	for arg in "$@"; do
		[[ ${arg} == --assume-ready || ${arg} == --unattended ]] || workloads+=("${arg}")
	done
	((${#workloads[@]} > 0)) || {
		printf 'confirmation requires at least one workload\n' >&2
		return 2
	}
	SAMPLE_WARMUP=${CONFIRM_WARMUP}
	SAMPLE_DURATION=${CONFIRM_DURATION}
	SAMPLE_REPEATS=${CONFIRM_REPEATS}
	run_series confirm "${output_dir}" "${workloads[@]}"
}

parse_args() {
	local arg
	# An `if`, not `[[ ]] && ...`: a false test as the function's last command
	# would return 1 and end the script under `set -e` whenever the final
	# argument is not --assume-ready.
	for arg in "$@"; do
		case "${arg}" in
		--assume-ready)
			ASSUME_READY=true
			;;
		--unattended)
			ASSUME_READY=true
			ATTENDANCE=unattended
			;;
		esac
	done
}

main() {
	(($# > 0)) || {
		usage
		return 2
	}
	local command=$1 terminal guard_status
	shift
	parse_args "$@"
	# The multi-terminal commands reject a bad PARITY_TERMINALS before anything else.
	case "${command}" in
	screen | steady | series | latency | pointer-screen | collector-smoke | confirm)
		parity_resolve_terminals || return
		;;
	esac
	# The single-terminal commands take the terminal positionally, so a base
	# without a usable binary is rejected here, before any session work.
	case "${command}" in
	smoke | collector-smoke-one)
		if [[ ${1:-} == freminal-base ]]; then
			parity_check_base_inputs || return
		fi
		;;
	esac
	# The preflights check the peers the run will measure, so they need the set.
	# PARITY_SCOPE=freminal-only checks no peer whatever the set is, so under it
	# the variable stays unread and a bad value cannot break the frame-times pass.
	case "${command}" in
	preflight | collector-preflight)
		if ! parity_freminal_only; then
			parity_resolve_terminals || return
		fi
		;;
	esac
	# Every command that touches the session resolves its environment first, so
	# a shell without WAYLAND_DISPLAY or HYPRLAND_INSTANCE_SIGNATURE still works.
	case "${command}" in
	preflight | collector-preflight | session-guard | smoke | profile-smoke | screen | steady | \
		series | latency | frametimes | pointer-screen | collector-smoke | collector-smoke-one | confirm)
		parity_resolve_session_env || return 1
		;;
	esac
	case "${command}" in
	preflight)
		preflight
		;;
	session-guard)
		# Both guards always run, so every problem is reported at once.
		guard_status=0
		parity_session_guard || guard_status=1
		parity_resource_guard || guard_status=1
		return "${guard_status}"
		;;
	collector-preflight)
		preflight
		collector_preflight
		;;
	smoke)
		(($# >= 2)) || {
			usage
			return 2
		}
		smoke "$1" "$2"
		;;
	profile-smoke)
		profile_smoke
		;;
	screen)
		run_screen "$@"
		;;
	steady)
		run_steady "$@"
		;;
	series)
		run_custom_series "$@"
		;;
	latency)
		run_latency "$@"
		;;
	frametimes)
		run_frametimes "$@"
		;;
	pointer-screen)
		run_pointer_screen "$@"
		;;
	collector-smoke)
		run_collector_smoke "$@"
		;;
	collector-smoke-one)
		(($# >= 1)) || {
			usage
			return 2
		}
		terminal=$1
		shift
		run_collector_smoke_one "${terminal}" "$@"
		;;
	confirm)
		(($# >= 2)) || {
			usage
			return 2
		}
		run_confirmation "$@"
		;;
	*)
		usage
		return 2
		;;
	esac
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
	main "$@"
fi
