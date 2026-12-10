#!/usr/bin/env bash
# One-command steady-workload parity capture for a machine that has nothing but
# a checkout of this repository, Nix and a Hyprland session.
#
#   assets/profiling/parity/capture-steady.sh [--prepare-only] [OUTPUT_FILE]
#
# It builds Freminal from the checked-out commit through the flake (sandboxed,
# so no worktree build cache is read), realises and verifies the pinned peers in
# pins.sh, builds the runner's own tools from the same nixpkgs revision, runs
# `run-matrix.sh steady`, and writes everything worth sending back (hardware,
# kernel, power policy, load, the runner's summary and raw tables) into ONE
# plain-text file. The file is written even when the run fails part-way.
#
# `--prepare-only` stops after the builds, the preflight and the system-info
# capture, and opens no window.
#
# `--unattended` runs the steady matrix with nobody at the machine. It forwards
# `--assume-ready` (no authorisation or per-window prompt), refuses to start
# unless the session is unlocked, every monitor is enabled with DPMS on and
# `sudo -n true` works, holds an idle/sleep inhibitor for the run only, and the
# runner re-checks the session before every window. With `--prepare-only` it
# performs those checks and nothing else.
#
#   assets/profiling/parity/capture-steady.sh --live-reading [--pid PID] [--seconds N] [OUTPUT_FILE]
#
# `--live-reading` builds nothing and opens nothing: it measures the Freminal
# that is already running with `btop` inside it, per thread, for N seconds
# (default 60), alongside the machine's power and CPU state and Freminal's
# effective configuration, and writes one result file. See live_reading.py.
#
#   assets/profiling/parity/capture-steady.sh --frame-times [--prepare-only] [--unattended] [OUTPUT_FILE]
#
# `--frame-times` measures the GUI thread's own frame time instead of CPU
# parity. It builds Freminal with `--features frame-profiling` (the same
# sandboxed flake build, with that cargo feature added), runs ONLY Freminal (no
# peers, no perf, no sudo) through `run-matrix.sh frametimes` with the usual
# desktop guards, and writes ONE result file: capture header, system information
# (CPU model, governor, power state, monitor refresh), and a per-workload table
# of per-phase and total frame times. See frame_times.py and Documents/PROFILING.md.
# The per-frame CSVs stay in the raw directory the result file names.
#
# Environment overrides (all optional):
#   FREMINAL_FLAKE_REF   flake to build Freminal from (default: this checkout
#                        at its exact commit); it must name a flake, and the
#                        package is always packages.<system>.freminal, built
#                        with its check phase disabled
#   FREMINAL_BIN         use this binary and skip the Freminal build
#   PARITY_GPU_PCI       PCI address of the GPU to read (default: detected;
#                        `none` records the GPU metric as unavailable)
#   PARITY_EXPECTED_RENDERER  renderer substring (default: any-hardware)
#   PARITY_ALLOW_GPU_UNAVAILABLE  see run-matrix.sh
#   PARITY_TERMINALS     NOT accepted by the steady capture: its report is the
#                        paired three-terminal summary, which a subset run does
#                        not produce, so a set value (even an empty one) is
#                        refused with exit status 2 before anything runs.
#                        --prepare-only passes it to `run-matrix.sh preflight`,
#                        which skips the peers it does not name and rejects a bad
#                        value; --frame-times (Freminal only) leaves it unread;
#                        --live-reading never calls the runner. Use
#                        run-matrix.sh directly for a subset run.
#   PARITY_STEADY_DURATION / PARITY_STEADY_REPEATS  shorten the run
#   PARITY_FRAMETIMES_DURATION / _WARMUP / _REPEATS / _WORKLOADS  shape the
#                        --frame-times run (defaults: 90 s, 5 s, 1, five workloads)
#   TMPDIR               parent of the raw output directory

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
readonly SCRIPT_DIR
# shellcheck source=assets/profiling/parity/pins.sh
source "${SCRIPT_DIR}/pins.sh"
# shellcheck source=assets/profiling/parity/workloads.sh
source "${SCRIPT_DIR}/workloads.sh"

readonly NIX_FEATURES='nix-command flakes'
readonly NIXPKGS_REF="github:NixOS/nixpkgs/${PARITY_NIXPKGS_REV}"
readonly FONT_FAMILY='CaskaydiaCove Nerd Font'
readonly QUIET_PSI_LIMIT=2.00
readonly QUIET_IDLE_FLOOR=90
readonly QUIET_BEFORE_ATTEMPTS=6
readonly QUIET_RETRY_SECONDS=10
readonly LOG_TAIL_LINES=80
readonly LIVE_DEFAULT_SECONDS=60
readonly LIVE_INTERVAL_SECONDS=2
readonly LIVE_LEAD_IN_SECONDS=5
# Variables whose values are recorded when the caller set them.
readonly -a OVERRIDE_VARS=(
	FREMINAL_FLAKE_REF FREMINAL_BIN PARITY_GPU_PCI PARITY_EXPECTED_RENDERER
	PARITY_ALLOW_GPU_UNAVAILABLE PARITY_STEADY_DURATION PARITY_STEADY_REPEATS
	PARITY_FRAMETIMES_DURATION PARITY_FRAMETIMES_WARMUP PARITY_FRAMETIMES_REPEATS
	PARITY_FRAMETIMES_WORKLOADS
	PARITY_EQUAL_GRID PARITY_TARGET_ROWS PARITY_TARGET_COLS
	WEZTERM_BIN GHOSTTY_BIN BTOP_BIN HTOP_BIN WATCH_BIN TMPDIR
)

# setup -> prepared -> running -> finished. The finaliser uses it to decide
# whether a run happened and what failed.
PHASE=setup
MODE=full
# `steady` (CPU parity) or `frame-times` (the GUI thread's per-frame timings).
PASS=steady
OUTPUT_FILE=
ROOT=
HOST=
STAMP=
RAW_DIR=
CAPTURE_LOG=
HEADER_FILE=
FREMINAL_EXE=
GPU_PCI=
RUNNER_STATUS=not-run
VMSTAT=
QUIET_PSI=
QUIET_IDLE=
QUIET_VMSTAT=
QUIET_VERDICT=
TOOL_PATH=
ATTENDANCE=attended
declare -a INHIBIT_CMD=()
LIVE_PID_ARG=
LIVE_SECONDS=${LIVE_DEFAULT_SECONDS}
LIVE_PID=
LIVE_PIDSTAT_PID=
# The background job running the runner and its log `tee`, and the file the
# runner's own pid is written to, while a pass is running (see run_runner).
RUNNER_JOB=
RUNNER_PID_FILE=
HYPR_STATE=unavailable

usage() {
	printf '%s\n' \
		'usage: capture-steady.sh [--prepare-only] [--unattended] [OUTPUT_FILE]' \
		'       capture-steady.sh --frame-times [--prepare-only] [--unattended] [OUTPUT_FILE]' \
		'       capture-steady.sh --live-reading [--pid PID] [--seconds N] [OUTPUT_FILE]' \
		'' \
		'  --prepare-only  build, verify and run the preflight, then write the result file;' \
		'                  opens no window' \
		'  --unattended    run with nobody present: no prompts, guarded and held awake' \
		'                  (steady mode; with --prepare-only it only runs the checks)' \
		'  --frame-times   measure the GUI thread per-frame timings: a frame-profiling build,' \
		'                  Freminal only, one result file (no peers, perf or sudo)' \
		'  --live-reading  measure the already-running Freminal (with btop in it) per thread;' \
		'                  builds no Freminal and opens no window' \
		'  --pid PID       the process to read (default: the one Freminal you own)' \
		"  --seconds N     reading length (default: ${LIVE_DEFAULT_SECONDS})" \
		'  OUTPUT_FILE     result file (default: ~/freminal-steady-<host>-<timestamp>.txt,' \
		'                  ~/freminal-frametimes-<host>-<timestamp>.txt for --frame-times,' \
		'                  or ~/freminal-live-<host>-<timestamp>.txt for --live-reading)'
}

parse_args() {
	local arg
	while (($# > 0)); do
		arg=$1
		shift
		case "${arg}" in
		--prepare-only) MODE=prepare-only ;;
		--live-reading) MODE='live-reading' ;;
		--unattended) ATTENDANCE=unattended ;;
		--frame-times) PASS=frame-times ;;
		--pid | --seconds)
			(($# > 0)) || {
				printf '%s needs a value\n' "${arg}" >&2
				exit 2
			}
			if [[ ${arg} == --pid ]]; then LIVE_PID_ARG=$1; else LIVE_SECONDS=$1; fi
			shift
			;;
		--pid=*) LIVE_PID_ARG=${arg#--pid=} ;;
		--seconds=*) LIVE_SECONDS=${arg#--seconds=} ;;
		-h | --help)
			usage
			exit 0
			;;
		-*)
			printf 'unknown option: %s\n' "${arg}" >&2
			usage >&2
			exit 2
			;;
		*)
			if [[ -n ${OUTPUT_FILE} ]]; then
				printf 'only one OUTPUT_FILE may be given\n' >&2
				exit 2
			fi
			OUTPUT_FILE=${arg}
			;;
		esac
	done
	if [[ ${MODE} != live-reading && (-n ${LIVE_PID_ARG} || ${LIVE_SECONDS} != "${LIVE_DEFAULT_SECONDS}") ]]; then
		printf -- '--pid and --seconds apply only to --live-reading\n' >&2
		exit 2
	fi
	if [[ ${MODE} == live-reading && ${PASS} == frame-times ]]; then
		printf -- '--frame-times applies to the steady capture, not to --live-reading\n' >&2
		exit 2
	fi
	if [[ ${MODE} == live-reading && ${ATTENDANCE} == unattended ]]; then
		printf -- '--unattended applies to the steady capture, not to --live-reading\n' >&2
		exit 2
	fi
	if [[ ${MODE} == live-reading ]]; then
		[[ ${LIVE_SECONDS} =~ ^[1-9][0-9]*$ ]] || {
			printf -- '--seconds must be a positive integer: %s\n' "${LIVE_SECONDS}" >&2
			exit 2
		}
		[[ -z ${LIVE_PID_ARG} || ${LIVE_PID_ARG} =~ ^[1-9][0-9]*$ ]] || {
			printf -- '--pid must be a positive integer: %s\n' "${LIVE_PID_ARG}" >&2
			exit 2
		}
	fi
}

# The steady capture's report is the paired three-terminal summary, and
# run-matrix.sh writes none for a subset run, so a set PARITY_TERMINALS would
# spend a whole matrix producing a report with no summary. Refuse it before any
# preflight, build, prompt or window. The other modes never run a multi-terminal
# command, so the variable cannot change what they measure: --prepare-only opens
# no window and only passes it on to `run-matrix.sh preflight` (which skips the
# peers it does not name and rejects a bad value), --frame-times runs under
# PARITY_SCOPE=freminal-only, which leaves it unread, and --live-reading never
# calls the runner.
reject_terminal_subset() {
	[[ ${MODE} == full && ${PASS} == steady && -v PARITY_TERMINALS ]] || return 0
	printf '%s\n' \
		"capture-steady.sh: PARITY_TERMINALS is set (${PARITY_TERMINALS@Q}), but the steady capture" \
		'reports the paired three-terminal summary, which a subset run does not produce.' \
		'Unset PARITY_TERMINALS, or run run-matrix.sh steady directly for a subset.' >&2
	exit 2
}

log() {
	printf '%s\n' "$*" | tee -a "${CAPTURE_LOG}"
}

fail() {
	log "ERROR: $*" >&2
	return 1
}

# Append one `key=value` line to the capture header.
note() {
	printf '%s=%s\n' "$1" "$2" >>"${HEADER_FILE}"
}

# Run nix with the features this script needs, whatever the user's nix.conf says.
nix_cmd() {
	nix --extra-experimental-features "${NIX_FEATURES}" "$@"
}

# `nix build` for one or more installables; stdout is the out paths, stderr
# (build progress) goes to the terminal and the capture log.
nix_build() {
	nix_cmd build --no-link --print-out-paths "$@" 2> >(tee -a "${CAPTURE_LOG}" >&2)
}

# ---------------------------------------------------------------------------
# Freminal
# ---------------------------------------------------------------------------

record_worktree_state() {
	local dirty=no
	if [[ -n $(git -C "${ROOT}" status --porcelain --untracked-files=no) ]]; then
		dirty=yes
		log 'WARNING: the working tree has uncommitted changes.'
		log '         Freminal is built from the committed tree only, so they are NOT in the build;'
		log '         the fixtures and scripts under assets/profiling/parity are read from the working tree.'
	fi
	note script_commit "$(git -C "${ROOT}" rev-parse HEAD)"
	note worktree_dirty "${dirty}"
}

# Evaluated with the flake reference and the system as arguments, so the
# reference is never spliced into Nix source.
readonly FREMINAL_PACKAGE_EXPR="{ flake, system }:
  (builtins.getFlake flake).packages.\${system}.freminal.overrideAttrs (_: { doCheck = false; })"

# Build the package with its check phase disabled. The measurement needs the
# release binary, not the package's test results, and the binary is identical
# either way: the tests run after the build and install nothing. Some tests also
# need facilities the Nix sandbox does not provide, which would fail the build
# for a reason unrelated to what is measured.
build_freminal() {
	local ref system out expr=${FREMINAL_PACKAGE_EXPR}
	if [[ ${PASS} == frame-times ]]; then
		expr=${FREMINAL_FRAME_TIMES_PACKAGE_EXPR}
		note freminal_features "frame-profiling (instrumented build: not a release-identical binary)"
	fi
	if [[ -n ${FREMINAL_BIN:-} ]]; then
		FREMINAL_EXE=${FREMINAL_BIN}
		note freminal_source "FREMINAL_BIN override (no build)"
		note freminal_exe "${FREMINAL_EXE}"
		[[ -x ${FREMINAL_EXE} ]] || fail "FREMINAL_BIN is not executable: ${FREMINAL_EXE}"
		return 0
	fi
	if [[ -n ${FREMINAL_FLAKE_REF:-} ]]; then
		ref=${FREMINAL_FLAKE_REF}
		[[ ${ref} != *'#'* ]] ||
			fail "FREMINAL_FLAKE_REF must name a flake, not an attribute (the package is always packages.<system>.freminal): ${ref}"
		note freminal_source "FREMINAL_FLAKE_REF override"
	else
		case "${ROOT}" in
		*[\ \?\#%]*) fail "checkout path contains a character a git+file flake ref cannot carry: ${ROOT}" ;;
		esac
		ref="git+file://${ROOT}?rev=$(git -C "${ROOT}" rev-parse HEAD)"
		note freminal_source "checkout commit via git+file flake ref"
	fi
	system=$(nix_cmd config show system) || fail 'cannot determine the nix system'
	note freminal_flake_ref "${ref}"
	note freminal_package "packages.${system}.freminal with doCheck=false"
	note freminal_check_phase skipped
	log "Building Freminal: ${ref} (check phase skipped)"
	log '(a first build compiles the whole workspace and can take a long time)'
	out=$(nix_build --expr "${expr}" --argstr flake "${ref}" --argstr system "${system}") ||
		fail "nix build of ${ref} failed"
	out=$(printf '%s\n' "${out}" | head -n 1)
	FREMINAL_EXE="${out}/bin/freminal"
	[[ -x ${FREMINAL_EXE} ]] || fail "built package has no executable bin/freminal: ${out}"
	note freminal_out "${out}"
	note freminal_exe "${FREMINAL_EXE}"
}

# The same package with the `frame-profiling` cargo feature added. The flake
# package does not expose features, and `buildFeatures` is consumed when
# `buildRustPackage` is called, so overriding it afterwards does nothing; the
# attribute the cargo build hook actually reads is `cargoBuildFeatures`. The
# feature is qualified with its crate because the build runs at the root of a
# multi-member workspace.
readonly FREMINAL_FRAME_TIMES_PACKAGE_EXPR="{ flake, system }:
  (builtins.getFlake flake).packages.\${system}.freminal.overrideAttrs (_: {
    doCheck = false;
    cargoBuildFeatures = [ \"freminal/frame-profiling\" ];
  })"
# A string that is in the binary only when the feature was compiled in: the
# tracing target of the per-frame line.
readonly FRAME_TIMES_TARGET='freminal::frame_times'

# Refuse a binary that cannot produce the per-frame lines (a plain build, or a
# FREMINAL_BIN override): the run would otherwise spend its time measuring nothing.
# The package's bin/freminal is a wrapper script around .freminal-wrapped.
verify_frame_times_build() {
	local exe=$1 candidate
	for candidate in "${exe}" "$(dirname -- "${exe}")/.freminal-wrapped"; do
		if [[ -f ${candidate} ]] && grep -aqF -- "${FRAME_TIMES_TARGET}" "${candidate}"; then
			note freminal_frame_times_instrumentation "present in ${candidate}"
			return 0
		fi
	done
	note freminal_frame_times_instrumentation "absent"
	fail "${exe} has no ${FRAME_TIMES_TARGET} instrumentation: build with --features frame-profiling (omit FREMINAL_BIN to let this script build it)"
}

# ---------------------------------------------------------------------------
# Pins and runner tools
# ---------------------------------------------------------------------------

# Realise one pinned attribute and fail unless it builds to the pinned out path.
verify_pin() {
	local attr=$1 expected=$2 printed
	log "Realising pin ${attr} at ${PARITY_NIXPKGS_REV}"
	printed=$(nix_build "${NIXPKGS_REF}#${attr}") ||
		fail "nix build of ${NIXPKGS_REF}#${attr} failed"
	if ! printf '%s\n' "${printed}" | grep -Fxq -- "${expected}"; then
		fail "pin mismatch for ${attr}: expected ${expected}, built $(printf '%s' "${printed}" | tr '\n' ' ')"
	fi
	printf '%s %s verified\n' "${attr}" "${expected}" >>"${RAW_DIR}/pins-verified.txt"
	log "pin ${attr} verified: ${expected}"
}

# Every pin, or for --frame-times only the two the run uses: btop for the
# btop-default workload and procps for the quiet check's vmstat. The peer
# terminals are not run, so they are neither built nor verified.
verify_pins() {
	local attr expected
	: >"${RAW_DIR}/pins-verified.txt"
	while read -r attr expected; do
		if [[ ${PASS} == frame-times && ${attr} != "${PARITY_BTOP_ATTR}" && ${attr} != "${PARITY_WATCH_ATTR}" ]]; then
			continue
		fi
		verify_pin "${attr}" "${expected}"
	done < <(parity_pin_table)
	if [[ ${PASS} == frame-times ]]; then
		note pins_verified "btop and procps only (see pins-verified section)"
	else
		note pins_verified "all (see pins-verified section)"
	fi
	note nixpkgs_rev "${PARITY_NIXPKGS_REV}"
}

# Build nixpkgs attributes from the pinned revision and put their bin
# directories first on PATH. vmstat for the quiet check comes from the pinned
# procps (already built as the `watch` pin), not from whatever the host provides.
build_pinned_tools() {
	local attr printed path
	local -a installables=()
	for attr in "$@"; do
		installables+=("${NIXPKGS_REF}#${attr}")
	done
	log "Building tools: $*"
	printed=$(nix_build "${installables[@]}") || fail 'building the tools failed'
	TOOL_PATH=
	while read -r path; do
		if [[ -d ${path}/bin ]]; then
			TOOL_PATH+="${path}/bin:"
			note tool_path "${path}/bin"
		fi
	done <<<"${printed}"
	PATH="${TOOL_PATH}${PATH}"
	export PATH
	VMSTAT="${PARITY_WATCH_OUT}/bin/vmstat"
}

# The tools run-matrix.sh requires. hyprctl and sudo come from the system.
build_runner_tools() {
	local -a attrs=(perf wtype jq pciutils python3)
	if [[ ${PASS} == frame-times ]]; then
		# No perf collector and no GPU counter in this pass.
		attrs=(wtype jq pciutils python3)
	elif [[ ${GPU_PCI} != none ]]; then
		attrs+=(amdgpu_top)
	fi
	if ! command -v fc-list >/dev/null 2>&1; then
		attrs+=(fontconfig)
	fi
	build_pinned_tools "${attrs[@]}"
}

# ---------------------------------------------------------------------------
# GPU
# ---------------------------------------------------------------------------

detect_gpu() {
	local node dev driver pci first_pci=
	{
		for node in /sys/class/drm/renderD*; do
			[[ -e ${node} ]] || continue
			dev=$(readlink -f "${node}/device" 2>/dev/null || true)
			driver=unknown
			if [[ -e ${dev}/driver ]]; then
				driver=$(basename "$(readlink -f "${dev}/driver")")
			fi
			pci=$(basename "${dev:-unknown}")
			printf '%s device=%s driver=%s\n' "${node##*/}" "${pci}" "${driver}"
			if [[ -z ${first_pci} && ${driver} == amdgpu && ${pci} =~ ^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-9a-f]$ ]]; then
				first_pci=${pci}
			fi
		done
		printf 'first_amdgpu_pci=%s\n' "${first_pci:-none}"
	} >"${RAW_DIR}/gpu-render-nodes.txt"
	if [[ -n ${PARITY_GPU_PCI:-} ]]; then
		GPU_PCI=${PARITY_GPU_PCI}
		note gpu_pci_source "PARITY_GPU_PCI override"
	else
		GPU_PCI=${first_pci:-none}
		note gpu_pci_source "detected: first amdgpu render node (see gpu-render-nodes section)"
	fi
	export PARITY_GPU_PCI=${GPU_PCI}
	if [[ ${GPU_PCI} == none ]]; then
		# The metric does not exist for this run; the runner refuses a blank
		# GPU cell unless told it is expected.
		export PARITY_ALLOW_GPU_UNAVAILABLE=1
	else
		export PARITY_ALLOW_GPU_UNAVAILABLE=${PARITY_ALLOW_GPU_UNAVAILABLE:-0}
	fi
	export PARITY_EXPECTED_RENDERER=${PARITY_EXPECTED_RENDERER:-any-hardware}
	note gpu_pci "${GPU_PCI}"
	note allow_gpu_unavailable "${PARITY_ALLOW_GPU_UNAVAILABLE}"
	note expected_renderer "${PARITY_EXPECTED_RENDERER}"
	log "GPU: ${GPU_PCI} (render nodes: $(tr '\n' ';' <"${RAW_DIR}/gpu-render-nodes.txt"))"
}

# ---------------------------------------------------------------------------
# Preflight
# ---------------------------------------------------------------------------

# Verify or derive XDG_RUNTIME_DIR, WAYLAND_DISPLAY and HYPRLAND_INSTANCE_SIGNATURE
# so the run never depends on what the calling shell happened to inherit, and
# record how each was obtained. A live reading can go on without a compositor,
# so there a failure only turns the window and monitor sections off.
resolve_session() {
	local key value
	if parity_resolve_session_env 2>/dev/null; then
		while IFS='=' read -r key value; do
			note "session_${key}" "${value}"
		done < <(parity_session_env_report)
		return 0
	fi
	if [[ ${MODE} == live-reading ]]; then
		log "WARNING: ${PARITY_SESSION_ENV_ERROR}"
		log '         Continuing without a compositor: the window and monitor sections will read unavailable.'
		note session_environment "unresolved: ${PARITY_SESSION_ENV_ERROR}"
		return 0
	fi
	fail "${PARITY_SESSION_ENV_ERROR}"
}

preflight_session() {
	command -v nix >/dev/null 2>&1 || fail 'nix is required'
	command -v hyprctl >/dev/null 2>&1 || fail 'hyprctl not found'
	hyprctl version >/dev/null 2>&1 || fail 'hyprctl cannot reach the compositor'
	[[ -x /run/current-system/sw/bin/bash ]] ||
		fail '/run/current-system/sw/bin/bash is missing (the fixtures need the NixOS system bash)'
}

preflight_font() {
	local fc_list fonts
	# Only the peer terminals need the system font; Freminal bundles its own.
	[[ ${PASS} == frame-times ]] && return 0
	fc_list=$(command -v fc-list) || fail 'fc-list is not available to check for the font'
	# Read the whole list first: `grep -q` closing the pipe early would make
	# `fc-list` fail under pipefail.
	fonts=$("${fc_list}" 2>/dev/null || true)
	grep -qi -- "${FONT_FAMILY}" <<<"${fonts}" ||
		fail "font '${FONT_FAMILY}' is not installed; WezTerm and Ghostty would fall back to another font (Freminal bundles its own)"
}

run_runner_preflight() {
	log 'Running run-matrix.sh preflight (opens no window)'
	if ! (
		cd "${ROOT}"
		FREMINAL_BIN="${FREMINAL_EXE}" "${SCRIPT_DIR}/run-matrix.sh" preflight
	) 2>&1 | tee -a "${CAPTURE_LOG}"; then
		fail 'run-matrix.sh preflight failed'
	fi
}

# ---------------------------------------------------------------------------
# System information. Nothing here may be fatal: a missing source reads
# `unavailable`.
# ---------------------------------------------------------------------------

kv_file() {
	local key=$1 file=$2
	if [[ -r ${file} ]]; then
		printf '%s=%s\n' "${key}" "$(tr '\n' ' ' <"${file}")"
	else
		printf '%s=unavailable\n' "${key}"
	fi
}

kv_cmd() {
	local key=$1 out
	shift
	if out=$("$@" 2>/dev/null) && [[ -n ${out} ]]; then
		printf '%s=%s\n' "${key}" "${out}"
	else
		printf '%s=unavailable\n' "${key}"
	fi
}

# Summarise the values of one sysfs file across many files as `value xN`.
kv_summary() {
	local key=$1 file
	shift
	local -a readable=()
	for file in "$@"; do
		[[ -r ${file} ]] && readable+=("${file}")
	done
	if ((${#readable[@]} == 0)); then
		printf '%s=unavailable\n' "${key}"
		return 0
	fi
	printf '%s=' "${key}"
	cat "${readable[@]}" 2>/dev/null | sort | uniq -c |
		awk '{ printf "%s%s x%s", sep, $2, $1; sep = ", " } END { print "" }'
}

# One line per monitor: name, mode, refresh rate (Hz) and scale.
monitors_summary() {
	hyprctl monitors -j |
		jq -r '[.[] | "\(.name) \(.width)x\(.height)@\(.refreshRate) scale=\(.scale)"] | join("; ")'
}

power_supply_info() {
	local dir file name found=no
	for dir in /sys/class/power_supply/*; do
		[[ -d ${dir} ]] || continue
		found=yes
		name=${dir##*/}
		for file in type online status capacity; do
			[[ -r ${dir}/${file} ]] && printf 'power_supply.%s.%s=%s\n' "${name}" "${file}" "$(<"${dir}/${file}")"
		done
	done
	[[ ${found} == yes ]] || printf 'power_supply=unavailable\n'
}

system_info() {
	local cpu
	printf '== identity ==\n'
	kv_cmd hostname uname -n
	printf 'date=%s\n' "$(date --iso-8601=seconds)"
	kv_cmd uname uname -a
	kv_file kernel_cmdline /proc/cmdline
	kv_cmd nixos_version nixos-version
	printf '\n== cpu ==\n'
	cpu=$(awk -F': ' '/^model name/ { print $2; exit }' /proc/cpuinfo 2>/dev/null || true)
	printf 'cpu_model=%s\n' "${cpu:-unavailable}"
	kv_cmd cpu_threads nproc --all
	kv_summary cpufreq_scaling_driver /sys/devices/system/cpu/cpufreq/policy*/scaling_driver
	kv_summary cpufreq_scaling_governor /sys/devices/system/cpu/cpufreq/policy*/scaling_governor
	kv_summary cpufreq_energy_performance_preference /sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference
	kv_summary cpuinfo_min_freq_khz /sys/devices/system/cpu/cpufreq/policy*/cpuinfo_min_freq
	kv_summary cpuinfo_max_freq_khz /sys/devices/system/cpu/cpufreq/policy*/cpuinfo_max_freq
	kv_summary scaling_min_freq_khz /sys/devices/system/cpu/cpufreq/policy*/scaling_min_freq
	kv_summary scaling_max_freq_khz /sys/devices/system/cpu/cpufreq/policy*/scaling_max_freq
	kv_file cpufreq_boost /sys/devices/system/cpu/cpufreq/boost
	kv_file amd_pstate_status /sys/devices/system/cpu/amd_pstate/status
	kv_file platform_profile /sys/firmware/acpi/platform_profile
	kv_cmd powerprofilesctl_get powerprofilesctl get
	kv_file perf_event_paranoid /proc/sys/kernel/perf_event_paranoid
	kv_file loadavg /proc/loadavg
	printf '\n== power supply ==\n'
	power_supply_info
	printf '\n== display ==\n'
	kv_cmd monitors monitors_summary
	printf '\n== gpu ==\n'
	if [[ -r ${RAW_DIR}/gpu-render-nodes.txt ]]; then
		cat "${RAW_DIR}/gpu-render-nodes.txt"
	fi
	if [[ ${GPU_PCI} != none ]] && command -v lspci >/dev/null 2>&1; then
		lspci -nn -s "${GPU_PCI}" 2>/dev/null || printf 'lspci=unavailable\n'
	fi
	printf '\n== lscpu ==\n'
	lscpu 2>/dev/null || printf 'lscpu=unavailable\n'
}

# One quiet-check sample: CPU pressure and idle time. Sets QUIET_PSI,
# QUIET_IDLE, QUIET_VMSTAT and QUIET_VERDICT (`yes` only when PSI some avg10 is
# below QUIET_PSI_LIMIT and the mean vmstat idle, the since-boot first line
# dropped, is at least QUIET_IDLE_FLOOR).
quiet_sample() {
	QUIET_PSI='' QUIET_IDLE='' QUIET_VMSTAT='' QUIET_VERDICT=no
	# PARITY_PSI_FILE replaces /proc/pressure/cpu in tests.
	local psi_file=${PARITY_PSI_FILE:-/proc/pressure/cpu}
	if [[ -r ${psi_file} ]]; then
		QUIET_PSI=$(awk '$1 == "some" { for (i = 2; i <= NF; i++) if ($i ~ /^avg10=/) { sub(/^avg10=/, "", $i); print $i; exit } }' "${psi_file}" || true)
	fi
	if [[ -x ${VMSTAT} ]]; then
		QUIET_VMSTAT=$("${VMSTAT}" 1 5 2>/dev/null || true)
		QUIET_IDLE=$(printf '%s\n' "${QUIET_VMSTAT}" | awk '
			NR == 2 { for (i = 1; i <= NF; i++) if ($i == "id") col = i }
			NR > 3 && col { sum += $col; n++ }
			END { if (n) printf "%.1f", sum / n }')
	fi
	if [[ -n ${QUIET_PSI} && -n ${QUIET_IDLE} ]] &&
		awk -v p="${QUIET_PSI}" -v i="${QUIET_IDLE}" -v pl="${QUIET_PSI_LIMIT}" -v il="${QUIET_IDLE_FLOOR}" \
			'BEGIN { exit !(p < pl && i >= il) }'; then
		QUIET_VERDICT=yes
	fi
}

# Record whether the machine is quiet in FILE: `quiet=yes` only when a sample
# passes. PSI some avg10 is a decaying 10-second average, so a check taken right
# after a build can read busy on an idle machine; up to MAX_ATTEMPTS samples are
# therefore taken QUIET_RETRY_SECONDS apart until one is quiet, and every
# attempt is recorded. Never aborts: a busy machine is recorded and warned
# about, not refused.
quiet_check() {
	local label=$1 file=$2 max_attempts=${3:-1} attempt=0 verdict=no body=''
	local last_psi='' last_idle=''
	while ((attempt < max_attempts)); do
		attempt=$((attempt + 1))
		quiet_sample
		verdict=${QUIET_VERDICT}
		last_psi=${QUIET_PSI}
		last_idle=${QUIET_IDLE}
		body+=$(printf '\n-- attempt %s --\ntime=%s\npsi_cpu_some_avg10=%s\nvmstat_idle_mean=%s\nquiet=%s\n-- vmstat 1 5 --\n%s\n' \
			"${attempt}" "$(date --iso-8601=seconds)" "${QUIET_PSI:-unavailable}" \
			"${QUIET_IDLE:-unavailable}" "${QUIET_VERDICT}" "${QUIET_VMSTAT:-unavailable}")
		body+=$'\n'
		[[ ${verdict} == yes || ${attempt} -ge ${max_attempts} ]] && break
		log "Machine not yet quiet ${label} the run (PSI some avg10=${last_psi:-?}, idle=${last_idle:-?}%); retrying in ${QUIET_RETRY_SECONDS}s (attempt ${attempt}/${max_attempts})."
		sleep "${QUIET_RETRY_SECONDS}"
	done
	{
		printf 'check=%s\n' "${label}"
		printf 'quiet=%s\n' "${verdict}"
		printf 'attempts=%s\n' "${attempt}"
		printf 'max_attempts=%s\n' "${max_attempts}"
		printf 'quiet_rule=psi_some_avg10<%s and mean vmstat idle>=%s\n' "${QUIET_PSI_LIMIT}" "${QUIET_IDLE_FLOOR}"
		printf '%s\n' "${body}"
	} >"${file}"
	if [[ ${verdict} != yes ]]; then
		log "WARNING: the machine is not quiet ${label} the run (PSI some avg10=${last_psi:-?}, idle=${last_idle:-?}%)."
		log '         Close other applications; the result is still recorded and marked quiet=no.'
	fi
}

# ---------------------------------------------------------------------------
# Live reading: the Freminal the maintainer already runs, with btop inside it
# ---------------------------------------------------------------------------

# The live reading needs only nix (for pinned tools) and /proc. A compositor
# is optional: without one the window section reads unavailable.
preflight_live() {
	command -v nix >/dev/null 2>&1 || fail 'nix is required'
	if command -v hyprctl >/dev/null 2>&1 && hyprctl version >/dev/null 2>&1; then
		HYPR_STATE=available
	fi
	note hyprctl "${HYPR_STATE}"
}

# Direct children of a process, taken from every thread's children list (the
# shell is forked by a thread that need not be the main one).
proc_children() {
	local file
	for file in /proc/"$1"/task/*/children; do
		[[ -r ${file} ]] && tr ' ' '\n' <"${file}"
	done | grep -v '^$' || true
}

proc_descendants() {
	local child
	while read -r child; do
		printf '%s\n' "${child}"
		proc_descendants "${child}"
	done < <(proc_children "$1")
}

# One variable of a process's environment.
proc_environ() {
	local pid=$1 var=$2
	tr '\0' '\n' <"/proc/${pid}/environ" 2>/dev/null |
		awk -v key="${var}" 'index($0, key "=") == 1 { print substr($0, length(key) + 2); exit }' || true
}

# The value following LONG or SHORT (or LONG=value) in the remaining arguments.
arg_value() {
	local long=$1 short=$2 previous='' arg
	shift 2
	for arg in "$@"; do
		if [[ -n ${previous} && (${previous} == "${long}" || ${previous} == "${short}") ]]; then
			printf '%s\n' "${arg}"
			return 0
		fi
		if [[ ${arg} == "${long}="* ]]; then
			printf '%s\n' "${arg#"${long}="}"
			return 0
		fi
		previous=${arg}
	done
	return 1
}

# The last value `KEY = value` takes inside the [cursor] table across FILES, in
# the order given (later layers override earlier ones).
cursor_value() {
	local key=$1
	shift
	awk -v key="${key}" '
		FNR == 1 { in_cursor = 0 }
		/^[[:space:]]*\[/ { in_cursor = ($0 ~ /^[[:space:]]*\[cursor\]/); next }
		in_cursor && $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
			v = $0
			sub(/^[^=]*=[[:space:]]*/, "", v)
			sub(/[[:space:]]*#.*$/, "", v)
			gsub(/"/, "", v)
			last = v
		}
		END { if (last != "") print last }' "$@"
}

# A `key = value` line of btop's flat config, quotes and case ignored.
btop_value() {
	local key=$1 file=$2
	awk -F= -v key="${key}" '
		$1 ~ "^[[:space:]]*" key "[[:space:]]*$" {
			v = $2
			gsub(/^[[:space:]"]+|[[:space:]"]+$/, "", v)
			print tolower(v)
			exit
		}' "${file}"
}

# True for processes of the invoking user (the only ones this mode may read).
owned_by_me() {
	[[ -d /proc/$1 && $(stat -c %u "/proc/$1" 2>/dev/null) == "$(id -u)" ]]
}

# Windows of a process, `pid<TAB>title<TAB>class`, from hyprctl.
hypr_windows() {
	[[ ${HYPR_STATE} == available ]] || return 0
	hyprctl clients -j 2>/dev/null |
		jq -r '.[] | [.pid, .title, .class] | @tsv' 2>/dev/null || true
}

describe_process() {
	local pid=$1 exe title
	exe=$(readlink "/proc/${pid}/exe" 2>/dev/null || printf unknown)
	title=$(hypr_windows | awk -F'\t' -v pid="${pid}" '$1 == pid { printf "%s\"%s\" (%s)", sep, $2, $3; sep = ", " }')
	printf '  pid %s  exe %s  windows: %s\n' "${pid}" "${exe}" "${title:-none found}"
}

# The one Freminal process the invoking user owns. A running freminal is
# `.freminal-wrapped` (the nix wrapper script execs it) or `freminal`.
select_live_pid() {
	local dir pid exe base
	local -a found=()
	if [[ -n ${LIVE_PID_ARG} ]]; then
		[[ -d /proc/${LIVE_PID_ARG} ]] || fail "no such process: ${LIVE_PID_ARG}"
		owned_by_me "${LIVE_PID_ARG}" || fail "refusing process ${LIVE_PID_ARG}: it is not owned by user $(id -un)"
		LIVE_PID=${LIVE_PID_ARG}
		note live_pid_source "--pid"
		return 0
	fi
	for dir in /proc/[0-9]*; do
		pid=${dir#/proc/}
		owned_by_me "${pid}" || continue
		exe=$(readlink "${dir}/exe" 2>/dev/null) || continue
		base=${exe##*/}
		base=${base% (deleted)}
		if [[ ${base} == freminal || ${base} == .freminal-wrapped ]]; then
			found+=("${pid}")
		fi
	done
	if ((${#found[@]} == 1)); then
		LIVE_PID=${found[0]}
		note live_pid_source "the only freminal process owned by $(id -un)"
		return 0
	fi
	log "ERROR: expected exactly one freminal process owned by $(id -un), found ${#found[@]}."
	for pid in "${found[@]}"; do
		describe_process "${pid}" | tee -a "${CAPTURE_LOG}"
	done
	log 'Pass --pid PID to choose one.'
	return 1
}

# Everything about the process and its surroundings that decides what it costs.
# Never fatal: a missing source reads `unavailable`.
live_state() {
	local pid=$1
	local exe config_arg xdg layer file shell_pid pty grid btop_pid btop_conf update_ms per_core
	local -a args=() layers=() btop_args=() kids=() all=()
	local blink shape

	printf '== process ==\n'
	exe=$(readlink "/proc/${pid}/exe" 2>/dev/null || printf unavailable)
	printf 'pid=%s\nexe=%s\n' "${pid}" "${exe}"
	printf 'exe_sha256=%s\n' "$(sha256sum "/proc/${pid}/exe" 2>/dev/null | cut -d' ' -f1)"
	printf 'cmdline=%s\n' "$(tr '\0' ' ' <"/proc/${pid}/cmdline" 2>/dev/null)"
	printf 'threads=%s\n' "$(find "/proc/${pid}/task" -mindepth 1 -maxdepth 1 2>/dev/null | wc -l)"
	mapfile -t kids < <(proc_children "${pid}")
	mapfile -t all < <(proc_descendants "${pid}")
	printf 'child_processes_direct=%s\n' "${#kids[@]}"
	printf 'descendant_processes_total=%s\n' "${#all[@]}"
	printf 'descendants (pid comm), a proxy for panes and tabs:\n'
	for file in "${all[@]}"; do
		printf '  %s %s\n' "${file}" "$(tr -d '\n' <"/proc/${file}/comm" 2>/dev/null)"
	done

	printf '\n== configuration ==\n'
	mapfile -d '' -t args <"/proc/${pid}/cmdline" 2>/dev/null
	if config_arg=$(arg_value --config '' "${args[@]:1}"); then
		layers=("${config_arg}")
		printf 'config_source=--config on the command line (all other layers skipped)\n'
	else
		xdg=$(proc_environ "${pid}" XDG_CONFIG_HOME)
		if [[ -z ${xdg} || ${xdg} != /* ]]; then
			xdg="$(proc_environ "${pid}" HOME)"
			xdg="${xdg:-${HOME}}/.config"
		fi
		layers=(/etc/freminal/config.toml "${xdg}/freminal/config.toml")
		file=$(proc_environ "${pid}" FREMINAL_CONFIG)
		[[ -n ${file} ]] && layers+=("${file}")
		printf 'config_source=layered: system, user, FREMINAL_CONFIG (in that order, later wins)\n'
	fi
	local -a present=()
	for layer in "${layers[@]}"; do
		if [[ -r ${layer} ]]; then
			present+=("${layer}")
			printf -- '-- config layer: %s (verbatim) --\n' "${layer}"
			cat "${layer}"
			printf -- '-- end of %s --\n' "${layer}"
		else
			printf -- '-- config layer: %s: absent --\n' "${layer}"
		fi
	done
	if ((${#present[@]} == 0)); then
		printf 'config_in_effect=absent / defaults\n'
	fi
	blink='' shape=''
	if ((${#present[@]} > 0)); then
		blink=$(cursor_value blink "${present[@]}" 2>/dev/null || true)
		shape=$(cursor_value shape "${present[@]}" 2>/dev/null || true)
	fi
	# CursorConfig::default() in freminal-common/src/config.rs: shape = Block, blink = true.
	printf 'cursor_blink=%s\n' "${blink:-true (not set; the built-in default is true)}"
	printf 'cursor_shape=%s\n' "${shape:-block (not set; the built-in default is block)}"
	for layer in "${present[@]}"; do
		printf 'cursor lines in %s:\n' "${layer}"
		awk '/^[[:space:]]*\[/ { in_cursor = ($0 ~ /^[[:space:]]*\[cursor\]/); next }
			in_cursor && /^[[:space:]]*(shape|blink)[[:space:]]*=/ { print "  " $0 }' "${layer}"
	done

	printf '\n== window ==\n'
	if [[ ${HYPR_STATE} == available ]]; then
		hyprctl clients -j 2>/dev/null |
			jq -r --argjson pid "${pid}" '.[] | select(.pid == $pid) |
				"window address=\(.address) title=\(.title) class=\(.class)\n  size=\(.size[0])x\(.size[1]) at=\(.at[0]),\(.at[1]) floating=\(.floating) fullscreen=\(.fullscreen) monitor=\(.monitor) workspace=\(.workspace.id) (\(.workspace.name))"' 2>/dev/null
		hyprctl clients -j 2>/dev/null |
			jq -r --argjson pid "${pid}" '.[] | select(.pid == $pid) | .monitor' 2>/dev/null |
			while read -r monitor; do
				hyprctl monitors -j 2>/dev/null |
					jq -r --argjson id "${monitor}" '.[] | select(.id == $id) |
						"monitor \(.name): \(.width)x\(.height)@\(.refreshRate)Hz scale=\(.scale)"' 2>/dev/null
			done
		hyprctl clients -j 2>/dev/null | jq -e --argjson pid "${pid}" 'any(.[]; .pid == $pid)' >/dev/null 2>&1 ||
			printf 'window=none found for this pid\n'
	else
		printf 'window=unavailable (hyprctl cannot reach a compositor)\n'
	fi
	grid=unknown
	for shell_pid in "${kids[@]}"; do
		pty=$(readlink "/proc/${shell_pid}/fd/0" 2>/dev/null || true)
		if [[ ${pty} == /dev/pts/* ]]; then
			grid=$(stty -F "${pty}" size 2>/dev/null || printf unknown)
			grid="${grid} (rows cols, from ${pty} of child ${shell_pid})"
			break
		fi
	done
	printf 'pty_grid=%s\n' "${grid}"

	printf '\n== btop ==\n'
	btop_pid=
	for file in "${all[@]}"; do
		case "$(tr -d '\n' <"/proc/${file}/comm" 2>/dev/null)" in
		btop | .btop-wrapped)
			btop_pid=${file}
			break
			;;
		esac
	done
	if [[ -z ${btop_pid} ]]; then
		printf 'btop_pid=none found among the descendants of %s\n' "${pid}"
		printf 'btop_proc_per_core=unknown\n'
		return 0
	fi
	mapfile -d '' -t btop_args <"/proc/${btop_pid}/cmdline" 2>/dev/null
	printf 'btop_pid=%s\nbtop_cmdline=%s\n' "${btop_pid}" "$(tr '\0' ' ' <"/proc/${btop_pid}/cmdline" 2>/dev/null)"
	if ! btop_conf=$(arg_value --config -c "${btop_args[@]:1}"); then
		xdg=$(proc_environ "${btop_pid}" XDG_CONFIG_HOME)
		if [[ -z ${xdg} ]]; then
			xdg="$(proc_environ "${btop_pid}" HOME)"
			xdg="${xdg:-${HOME}}/.config"
		fi
		btop_conf="${xdg}/btop/btop.conf"
	fi
	printf 'btop_config=%s\n' "${btop_conf}"
	if [[ -r ${btop_conf} ]]; then
		update_ms=$(btop_value update_ms "${btop_conf}")
		per_core=$(btop_value proc_per_core "${btop_conf}")
		printf 'btop_update_ms=%s\n' "${update_ms:-unavailable}"
		printf 'btop_proc_per_core=%s\n' "${per_core:-unavailable}"
	else
		printf 'btop_update_ms=unavailable (config absent; btop then uses its default of 2000)\n'
		printf 'btop_proc_per_core=unavailable (config absent; btop then uses its default of false)\n'
	fi
}

# `yes`, `no` or `unknown`, from the `btop_proc_per_core=` line of live-state.txt.
live_btop_per_core() {
	local value
	value=$(sed -n 's/^btop_proc_per_core=//p' "${RAW_DIR}/live-state.txt" | head -n 1)
	case "${value}" in
	true) printf 'yes\n' ;;
	false) printf 'no\n' ;;
	unavailable*) printf 'no\n' ;; # config absent: btop's default is false
	*) printf 'unknown\n' ;;
	esac
}

live_instructions() {
	local seconds=$1
	printf '%s\n' \
		'' \
		"Live reading of pid ${LIVE_PID}: ${seconds} seconds, ${LIVE_INTERVAL_SECONDS}-second intervals." \
		'Keep the freminal window exactly as you normally use it, with btop running in it.' \
		'Do not type, click, scroll, resize or move the pointer over it until this finishes.' \
		'When it ends you will be asked for the CPU% btop shows for freminal.' |
		tee -a "${CAPTURE_LOG}"
}

# Sample for LIVE_SECONDS: pidstat per thread and the /proc reader, over the
# same interval. The /proc reader is the one that computes btop's figure.
live_sample() {
	local count status=0
	count=$(((LIVE_SECONDS + LIVE_INTERVAL_SECONDS - 1) / LIVE_INTERVAL_SECONDS))
	LC_ALL=C S_TIME_FORMAT=ISO pidstat -t -u -p "${LIVE_PID}" "${LIVE_INTERVAL_SECONDS}" "${count}" \
		>"${RAW_DIR}/pidstat.txt" 2>&1 &
	LIVE_PIDSTAT_PID=$!
	python3 "${SCRIPT_DIR}/live_reading.py" run --pid "${LIVE_PID}" \
		--seconds "${LIVE_SECONDS}" --interval "${LIVE_INTERVAL_SECONDS}" \
		--btop-proc-per-core "$(live_btop_per_core)" \
		--snapshots "${RAW_DIR}/live-snapshots.json" >"${RAW_DIR}/live-reading.txt" 2>>"${CAPTURE_LOG}" ||
		status=$?
	wait "${LIVE_PIDSTAT_PID}" || true
	LIVE_PIDSTAT_PID=
	return "${status}"
}

# Free text the maintainer read off btop; recorded verbatim, may be empty.
ask_btop_reading() {
	local reply=
	if [[ -t 0 ]]; then
		read -r -p "CPU% btop shows for freminal (free text, may be blank): " reply || true
	else
		reply='(not asked: stdin is not a terminal)'
	fi
	printf '%s\n' "${reply}" >"${RAW_DIR}/btop-reported.txt"
}

run_live_reading() {
	local pid_exe
	PHASE=running
	log "Reading pid ${LIVE_PID} for ${LIVE_SECONDS} s (no freminal build, no window)."
	live_instructions "${LIVE_SECONDS}"
	if [[ -t 0 ]]; then
		log "Starting in ${LIVE_LEAD_IN_SECONDS} seconds: switch to the freminal window now."
		sleep "${LIVE_LEAD_IN_SECONDS}"
	fi
	quiet_check before "${RAW_DIR}/quiet-before.txt" 1
	live_sample || fail 'the live reading failed; see the live-reading section'
	PHASE=finished
	pid_exe=$(readlink "/proc/${LIVE_PID}/exe" 2>/dev/null || printf 'exited')
	note live_exe_after "${pid_exe}"
	ask_btop_reading
}

main_live() {
	preflight_live
	select_live_pid
	note live_pid "${LIVE_PID}"
	note live_seconds "${LIVE_SECONDS}"
	detect_gpu
	: >"${RAW_DIR}/pins-verified.txt"
	verify_pin "${PARITY_WATCH_ATTR}" "${PARITY_WATCH_OUT}"
	build_pinned_tools sysstat python3 jq pciutils
	note pidstat "$(command -v pidstat || printf unavailable)"
	note pidstat_version "$(pidstat -V 2>&1 | head -n 1)"
	(
		set +e
		set +o pipefail
		system_info
	) >"${RAW_DIR}/system-info.txt"
	(
		set +e
		set +o pipefail
		live_state "${LIVE_PID}"
	) >"${RAW_DIR}/live-state.txt"
	run_live_reading
}

# ---------------------------------------------------------------------------
# Result file
# ---------------------------------------------------------------------------

section() {
	local name=$1 file=${2:-}
	printf '\n==== %s ====\n' "${name}"
	if [[ -n ${file} && -r ${file} ]]; then
		cat "${file}"
	elif [[ -n ${file} ]]; then
		printf '(not produced)\n'
	fi
}

# Every distinct Freminal renderer string the samples recorded, with a count.
gl_renderers() {
	find "${RAW_DIR}" -type f -name gl-renderer -exec cat {} + 2>/dev/null | sort | uniq -c
}

write_result() {
	local status=$1 out=$2 renderers
	note capture_exit_status "${status}"
	note runner_exit_status "${RUNNER_STATUS}"
	note phase "${PHASE}"
	note finished_at "$(date --iso-8601=seconds)"
	mkdir -p "$(dirname -- "${out}")"
	{
		if [[ ${MODE} == live-reading ]]; then
			printf 'freminal live per-thread reading\n'
		elif [[ ${PASS} == frame-times ]]; then
			printf 'freminal GUI-thread frame-time capture\n'
		else
			printf 'freminal steady-workload parity capture\n'
		fi
		section capture-header "${HEADER_FILE}"
		section pins-verified "${RAW_DIR}/pins-verified.txt"
		section system-info "${RAW_DIR}/system-info.txt"
		section quiet-before "${RAW_DIR}/quiet-before.txt"
		if [[ ${MODE} == live-reading ]]; then
			section live-state "${RAW_DIR}/live-state.txt"
			section live-reading "${RAW_DIR}/live-reading.txt"
			section pidstat "${RAW_DIR}/pidstat.txt"
			section btop-reported-cpu "${RAW_DIR}/btop-reported.txt"
			section quiet-after "${RAW_DIR}/quiet-after.txt"
		elif [[ ${MODE} == prepare-only ]]; then
			section prepare-only
			printf 'no window was opened and no measurement was taken\n'
		elif [[ ${PASS} == frame-times ]]; then
			section quiet-after "${RAW_DIR}/quiet-after.txt"
			section frametimes-config.txt "${RAW_DIR}/frametimes-config.txt"
			section frame-times-summary.txt "${RAW_DIR}/frame-times-summary.txt"
			section frametimes-intervals.csv "${RAW_DIR}/frametimes-intervals.csv"
			section gl-renderer
			renderers=$(gl_renderers)
			printf '%s\n' "${renderers:-(none recorded)}"
			section frame-csv-directory
			printf '%s\n' "${RAW_DIR}/frame-times (one CSV per interval, listed in the summary)"
		else
			section quiet-after "${RAW_DIR}/quiet-after.txt"
			section environment.txt "${RAW_DIR}/environment.txt"
			section steady-summary.txt "${RAW_DIR}/steady-summary.txt"
			section steady-samples.csv "${RAW_DIR}/steady-samples.csv"
			section steady-frames.csv "${RAW_DIR}/steady-frames.csv"
			section gl-renderer
			renderers=$(gl_renderers)
			printf '%s\n' "${renderers:-(none recorded)}"
		fi
		if [[ ${status} -ne 0 || ${RUNNER_STATUS} != 0 && ${MODE} == full ]]; then
			section failure
			printf 'capture exit status: %s\nrunner exit status: %s\nphase: %s\n' \
				"${status}" "${RUNNER_STATUS}" "${PHASE}"
			section "capture-log-tail (last ${LOG_TAIL_LINES} lines)"
			# Nix's per-path download and build progress would otherwise fill
			# the whole tail and hide the script's own messages.
			grep -Ev "^(copying path|building) '" "${CAPTURE_LOG}" 2>/dev/null |
				tail -n "${LOG_TAIL_LINES}" || true
			if [[ -r ${RAW_DIR}/runner.log ]]; then
				section "runner-log-tail (last ${LOG_TAIL_LINES} lines)"
				tail -n "${LOG_TAIL_LINES}" "${RAW_DIR}/runner.log" || true
			fi
		fi
	} >"${out}"
}

finalize() {
	local status=$?
	trap - EXIT
	set +e
	# A runner still alive means the pass was interrupted; it must be gone
	# before the after-run quiet check measures the machine.
	stop_runner
	# A pidstat still running means the reading was interrupted.
	if [[ -n ${LIVE_PIDSTAT_PID} ]]; then
		kill "${LIVE_PIDSTAT_PID}" 2>/dev/null
		wait "${LIVE_PIDSTAT_PID}" 2>/dev/null
	fi
	# After any run that started, whether it finished or was interrupted.
	if [[ (${PHASE} == running || ${PHASE} == finished) && ! -e ${RAW_DIR}/quiet-after.txt ]]; then
		quiet_check after "${RAW_DIR}/quiet-after.txt"
	fi
	ensure_frame_times_summary
	if [[ -n ${RAW_DIR} ]]; then
		write_result "${status}" "${OUTPUT_FILE}"
		printf '\nResult file: %s\nRaw directory: %s\n' "${OUTPUT_FILE}" "${RAW_DIR}"
	fi
	exit "${status}"
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

record_overrides() {
	local var
	for var in "${OVERRIDE_VARS[@]}"; do
		if [[ -n ${!var+x} ]]; then
			note "override_${var}" "${!var}"
		fi
	done
}

# Before any window in an unattended run: the session must be unlocked, every
# monitor enabled with DPMS on, and sudo non-interactive; then take the idle
# inhibitor (or record that none is available). The runner repeats the session
# checks before each window.
preflight_unattended() {
	log 'Unattended: checking the session (lock, monitors, sudo) before any window'
	if ! (
		cd "${ROOT}"
		"${SCRIPT_DIR}/run-matrix.sh" session-guard
	) 2>&1 | tee -a "${CAPTURE_LOG}"; then
		fail 'the session is not ready for an unattended run'
	fi
	setup_idle_inhibitor
}

# An idle/sleep inhibitor held only while the runner is alive: it is the
# runner's parent process, so it is released when the runner exits, however it
# ends. Where the host cannot grant one, the per-window session checks are the
# remaining protection and the header says so.
setup_idle_inhibitor() {
	local -a cmd=(systemd-inhibit --what=idle:sleep --who=freminal-parity
		--why='steady parity capture is running' --mode=block)
	if command -v systemd-inhibit >/dev/null 2>&1 && "${cmd[@]}" true >/dev/null 2>&1; then
		INHIBIT_CMD=("${cmd[@]}")
		note idle_inhibitor "systemd-inhibit --what=idle:sleep, held for the run only"
	else
		INHIBIT_CMD=()
		note idle_inhibitor "unavailable (the per-window session checks still run)"
		log 'WARNING: no idle/sleep inhibitor could be taken; only the per-window session checks protect the run.'
	fi
}

# Run the runner command in "$@" with its output teed to runner.log, and return
# its exit status.
#
# It runs as a background job that this shell waits for, not as a foreground
# pipeline: bash defers a trap until a foreground pipeline ends, so a TERM would
# otherwise change nothing until the whole matrix had finished. With `wait` the
# trap runs at once and stop_runner can end the runner before anything else
# measures the machine. The pid file holds the runner's own pid (the subshell
# that `exec`s into it) because `$!` is the job that also owns `tee`.
run_runner() {
	local status
	RUNNER_PID_FILE=${RAW_DIR}/runner.pid
	rm -f "${RUNNER_PID_FILE}"
	set +e
	(
		cd "${ROOT}"
		(
			printf '%s\n' "${BASHPID}" >"${RUNNER_PID_FILE}"
			export FREMINAL_BIN="${FREMINAL_EXE}"
			exec "$@"
		) 2>&1 | tee "${RAW_DIR}/runner.log"
		exit "${PIPESTATUS[0]}"
	) &
	RUNNER_JOB=$!
	wait "${RUNNER_JOB}"
	status=$?
	RUNNER_JOB=
	set -e
	return "${status}"
}

# Ask a runner that is still alive to stop, and wait until it and its log `tee`
# are gone. The runner's own TERM trap tears down its windows, so when this
# returns nothing it started is still running. Does nothing when no pass is
# running. (A Ctrl-C reaches this shell and the runner's process group alike,
# but a background job ignores INT, so the INT trap forwards TERM too.)
stop_runner() {
	local job=${RUNNER_JOB} pid=
	[[ -n ${job} ]] || return 0
	RUNNER_JOB=
	if [[ -r ${RUNNER_PID_FILE} ]]; then
		pid=$(<"${RUNNER_PID_FILE}")
	fi
	# Before the runner wrote its pid there is only the job itself.
	: "${pid:=${job}}"
	# Stop the runner, then the foreground command it is waiting on. The runner
	# is a bash script that is usually in a long foreground `sleep` (a sample),
	# and bash holds a trap until the foreground command ends, so TERM alone
	# would leave `wait` blocked for up to the length of the sample. Ending that
	# command lets the pending trap run at once, which is why the order matters:
	# with the command ended first, the runner would start its next sleep before
	# the TERM arrived.
	if [[ ${ATTENDANCE} == unattended && ${#INHIBIT_CMD[@]} -gt 0 ]]; then
		# The recorded process is the idle inhibitor, which runs the real runner
		# as its child and does not pass a TERM on. The same two steps apply one
		# level down: the runner, then the command it is sitting in. The
		# children are listed first because they are reparented once the
		# inhibitor exits. Before the runner has started there is nothing below
		# the inhibitor, so it is stopped itself.
		local -a runners=()
		mapfile -t runners < <(pgrep -P "${pid}")
		if [[ ${#runners[@]} -eq 0 ]]; then
			kill -TERM "${pid}" 2>/dev/null
		fi
		local runner_pid
		for runner_pid in "${runners[@]}"; do
			kill -TERM "${runner_pid}" 2>/dev/null
			# (`pkill` sends TERM by default; the `-TERM` spelling is not
			# accepted by every procps.)
			pkill -P "${runner_pid}" 2>/dev/null
		done
	else
		# The recorded process is the runner itself (or, before it has written
		# its pid, the plain subshell that stands in for it).
		kill -TERM "${pid}" 2>/dev/null
		pkill -P "${pid}" 2>/dev/null
	fi
	wait "${job}" 2>/dev/null
}

run_steady() {
	local status
	local -a runner=("${SCRIPT_DIR}/run-matrix.sh" steady "${RAW_DIR}")
	PHASE=running
	if [[ ${ATTENDANCE} == unattended ]]; then
		log 'Starting run-matrix.sh steady unattended: no prompts; the session is checked before every window.'
		runner=("${INHIBIT_CMD[@]}" "${runner[@]}" --assume-ready --unattended)
	else
		log 'Starting run-matrix.sh steady. It asks you to authorise the matrix and for sudo once;'
		log 'then leave every spawned window focused and untouched until it finishes.'
	fi
	status=0
	run_runner "${runner[@]}" || status=$?
	RUNNER_STATUS=${status}
	PHASE=finished
	return "${status}"
}

# The frame-times pass: freminal only, through the runner's `frametimes` command.
# The runner writes frame-times-summary.txt when it finishes; finalize writes it
# from whatever was measured when it does not.
run_frame_times() {
	local status
	local -a runner=("${SCRIPT_DIR}/run-matrix.sh" frametimes "${RAW_DIR}")
	PHASE=running
	if [[ ${ATTENDANCE} == unattended ]]; then
		log 'Starting run-matrix.sh frametimes unattended: no prompts; the session is checked before every window.'
		runner=("${INHIBIT_CMD[@]}" "${runner[@]}" --assume-ready --unattended)
	else
		log 'Starting run-matrix.sh frametimes. It asks you to authorise the run once;'
		log 'then leave every spawned window focused and untouched until it finishes.'
	fi
	status=0
	run_runner "${runner[@]}" || status=$?
	RUNNER_STATUS=${status}
	PHASE=finished
	return "${status}"
}

# After a frame-times run that stopped early the runner never wrote its summary;
# report on the intervals that were measured so the result file still carries them.
ensure_frame_times_summary() {
	[[ ${PASS} == frame-times && -s ${RAW_DIR}/frametimes-intervals.csv &&
		! -e ${RAW_DIR}/frame-times-summary.txt ]] || return 0
	python3 "${SCRIPT_DIR}/frame_times.py" report --manifest "${RAW_DIR}/frametimes-intervals.csv" \
		--csv-dir "${RAW_DIR}/frame-times" >"${RAW_DIR}/frame-times-summary.txt" 2>&1
}

main() {
	parse_args "$@"
	reject_terminal_subset
	ROOT=$(git -C "${SCRIPT_DIR}" rev-parse --show-toplevel)
	cd "${ROOT}"
	HOST=$(uname -n)
	STAMP=$(date +%Y%m%d-%H%M%S)
	if [[ ${MODE} == live-reading ]]; then
		RAW_DIR="${TMPDIR:-/tmp}/freminal-live-${HOST}-${STAMP}"
		: "${OUTPUT_FILE:=${HOME}/freminal-live-${HOST}-${STAMP}.txt}"
	elif [[ ${PASS} == frame-times ]]; then
		RAW_DIR="${TMPDIR:-/tmp}/freminal-frametimes-${HOST}-${STAMP}"
		: "${OUTPUT_FILE:=${HOME}/freminal-frametimes-${HOST}-${STAMP}.txt}"
	else
		RAW_DIR="${TMPDIR:-/tmp}/freminal-steady-${HOST}-${STAMP}"
		: "${OUTPUT_FILE:=${HOME}/freminal-steady-${HOST}-${STAMP}.txt}"
	fi
	mkdir -p "${RAW_DIR}"
	CAPTURE_LOG="${RAW_DIR}/capture.log"
	HEADER_FILE="${RAW_DIR}/capture-header.txt"
	: >"${CAPTURE_LOG}"
	: >"${HEADER_FILE}"
	trap finalize EXIT
	trap 'stop_runner; exit 130' INT
	trap 'stop_runner; exit 143' TERM

	note started_at "$(date --iso-8601=seconds)"
	note mode "${MODE}"
	note pass "${PASS}"
	note unattended "$([[ ${ATTENDANCE} == unattended ]] && printf yes || printf no)"
	note raw_dir "${RAW_DIR}"
	note result_file "${OUTPUT_FILE}"
	record_overrides
	resolve_session

	if [[ ${MODE} == live-reading ]]; then
		note script_commit "$(git -C "${ROOT}" rev-parse HEAD)"
		main_live
		return
	fi
	record_worktree_state
	if [[ ${PASS} == frame-times ]]; then
		# Read by run-matrix.sh and workloads.sh: no peers, no perf, no sudo.
		export PARITY_SCOPE=freminal-only
		note scope freminal-only
	fi

	preflight_session
	detect_gpu
	build_freminal
	if [[ ${PASS} == frame-times ]]; then
		verify_frame_times_build "${FREMINAL_EXE}"
	fi
	verify_pins
	build_runner_tools
	preflight_font
	run_runner_preflight
	(
		set +e
		set +o pipefail
		system_info
	) >"${RAW_DIR}/system-info.txt"
	quiet_check before "${RAW_DIR}/quiet-before.txt" "${QUIET_BEFORE_ATTEMPTS}"
	PHASE=prepared
	if [[ ${ATTENDANCE} == unattended ]]; then
		preflight_unattended
	fi

	if [[ ${MODE} == prepare-only ]]; then
		log 'Prepare-only: builds, pins and preflight passed; no window opened.'
		return 0
	fi
	if [[ ${PASS} == frame-times ]]; then
		run_frame_times
	else
		run_steady
	fi
}

main "$@"
