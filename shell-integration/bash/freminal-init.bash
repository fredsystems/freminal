# freminal-shell-integration v9
# shellcheck shell=bash
#
# Freminal bash integration — loaded automatically when Freminal spawns bash.
#
# Freminal starts bash in one of two ways, so that this script is read
# regardless of how the user normally invokes bash:
#   - a login bash (the default program on Unix): `bash --posix --login` with
#     `ENV=<this file>`.  An interactive bash in POSIX mode reads only $ENV and
#     none of its own startup files, so this script reads them itself (Step 2).
#   - a non-login bash (an explicitly configured shell, or any bash on
#     Windows): `bash --rcfile <this file>`.  Bash has already read its own
#     compiled-in system bashrc, if it has one; this script reads ~/.bashrc.
# See `freminal-terminal-emulator/src/io/pty.rs::run_terminal` for the spawn
# site and Documents/DESIGN_DECISIONS.md ("Shell Integration Architecture")
# for the rationale.
#
# Emits OSC 133 (FinalTerm/FTCS) prompt + command markers and OSC 7 cwd
# updates so Freminal can render command blocks, exit-status gutters, and
# command-aware navigation.  The markers are canonical OSC 133 and each one
# carries the option `aid=freminal-<pid>` (`<pid>` is this shell's `$$`),
# which is how Freminal recognises them as its own.
#
# This file is overwritten on every freminal launch — do NOT edit it.
# To opt out of shell-integration injection, set
# `[shell_integration] set_term_program = false` in ~/.config/freminal/config.toml.

# Sourced from one of the startup files this script reads (Step 2): the outer
# run is still reading them and will install the integration when it is done,
# so this run has nothing to add.  The flag is deliberately not exported, so no
# child shell inherits it.  Without this, a ~/.bashrc that sources this file
# would read itself again, and again, until bash ran out of stack.
if [ -n "${__freminal_reading_startup+x}" ]; then
	return 0
fi

# Step 1: cancel POSIX mode so the user's interactive features (history
# expansion, aliases, etc.) work normally.  A login bash is launched with
# --posix only so it would honour $ENV; we don't actually want POSIX
# semantics for the user's shell session.  (A non-login bash started with
# --rcfile is not in POSIX mode and this is a no-op for it.)
set +o posix

# Give $ENV back.  Freminal points ENV at this file only so a login bash in
# POSIX mode reads it.  Left exported, every interactive `sh` or `bash --posix`
# started in the session would read it too and run this integration again, and
# the user's own ENV would be lost.  Freminal keeps the user's value in
# __FREMINAL_BASH_ENV (set, possibly empty, when the user had an ENV) and asks
# for the restore with __FREMINAL_BASH_RESTORE_ENV=1; neither sentinel is
# left behind for the children.  The restore request is also how this script
# knows it is running as the login launch (the other launch never sets it), so
# it is remembered in __freminal_posix_launch before the sentinel goes.
__freminal_posix_launch=""
if [ "${__FREMINAL_BASH_RESTORE_ENV-}" = "1" ]; then
	__freminal_posix_launch=1
	if [ -n "${__FREMINAL_BASH_ENV+x}" ]; then
		export ENV="${__FREMINAL_BASH_ENV}"
	else
		unset ENV
	fi
	unset __FREMINAL_BASH_ENV __FREMINAL_BASH_RESTORE_ENV
fi

# Undo what starting in POSIX mode left behind, so the login shell is the one
# bash would have started without freminal.  Bash chooses these defaults while
# it initialises in POSIX mode, and `set +o posix` does not undo them (bash's
# own switch out of POSIX mode resets only a few options):
#   - HISTFILE is ~/.sh_history instead of ~/.bash_history.  Bash reads the
#     history file after the $ENV file has run, so the reset below is the file
#     it loads at startup.
#   - MAILCHECK is 600 instead of 60.
#   - `inherit_errexit` is on (bash 4.4 and later), and `shift_verbose` is
#     turned off by `set +o posix` even when the user's environment asked for it.
# A HISTFILE or MAILCHECK that came from the environment (exported) is the
# user's own and is kept.  Exported functions whose names are not identifiers
# cannot be restored from here: bash does not import them in POSIX mode and they
# are gone by the time this runs.
__freminal_var_is_exported() {
	local declaration flags
	declaration="$(declare -p "$1" 2>/dev/null)"
	flags="${declaration#declare -}"
	flags="${flags%% *}"
	case "${flags}" in
	*x*) return 0 ;;
	esac
	return 1
}
# Succeeds when this bash has the `shopt` option $1.  `shopt -p` prints the
# option's `shopt -s|-u` line when it exists, whether it is on or off (its
# status says which, so it cannot be the test), and prints nothing for a name it
# does not know.  `--` ends shopt's options, so an inherited name such as `-p`
# is looked up as a name (and skipped) rather than taken as a flag.
__freminal_has_shopt() {
	case "$(shopt -p -- "$1" 2>/dev/null)" in
	"shopt -"*) return 0 ;;
	esac
	return 1
}
if [ -n "${__freminal_posix_launch}" ]; then
	__freminal_home=~
	if [ "${HISTFILE-}" = "${__freminal_home}/.sh_history" ] && ! __freminal_var_is_exported HISTFILE; then
		HISTFILE="${__freminal_home}/.bash_history"
	fi
	if [ "${MAILCHECK-}" = "600" ] && ! __freminal_var_is_exported MAILCHECK; then
		MAILCHECK=60
	fi
	unset __freminal_home
	# `inherit_errexit` is the third default POSIX-mode startup turns on, and
	# it exists only in bash 4.4 and later, so it is reset only where the option
	# is known.  The BASHOPTS the shell was given reads back as the live state
	# once bash is up, which hides the user's own options from this script;
	# freminal passes that value in __FREMINAL_BASH_OPTS.  Every option it names
	# is turned on again, which is what bash does with an exported BASHOPTS at
	# startup (a name this bash does not know is skipped, silently, as bash
	# skips it).  The sentinel is removed so no child sees it.
	if __freminal_has_shopt inherit_errexit; then
		shopt -u inherit_errexit
	fi
	__freminal_opts="${__FREMINAL_BASH_OPTS-}"
	while [ -n "${__freminal_opts}" ]; do
		__freminal_opt="${__freminal_opts%%:*}"
		if [ "${__freminal_opt}" = "${__freminal_opts}" ]; then
			__freminal_opts=""
		else
			__freminal_opts="${__freminal_opts#*:}"
		fi
		if [ -n "${__freminal_opt}" ] && __freminal_has_shopt "${__freminal_opt}"; then
			# Read-only entries such as `login_shell` refuse; that is fine.
			shopt -s -- "${__freminal_opt}" 2>/dev/null
		fi
	done
	unset __freminal_opts __freminal_opt __FREMINAL_BASH_OPTS
	# The login shell's `$0` is `-bash` (bash sets it from the leading dash of
	# argv[0]), and startup files and the default prompt (`\s`) look at it.
	# Freminal starts this launch as `bash --posix --login`, so `$0` is the
	# shell's path.  `BASH_ARGV0` assigns `$0` in bash 5.0 and later; older bash
	# treats it as a plain variable and `$0` stays the path.  `ps` still shows the
	# path, and an unset HOME is not filled in from the password database as it
	# would be for `-bash`; the `~` below finds the files either way.
	BASH_ARGV0="-${0##*/}"
fi
unset -f __freminal_var_is_exported __freminal_has_shopt
unset __freminal_posix_launch

# Step 2: read the startup files bash itself would read for this kind of
# shell (bash's own startup, shell.c `execute_profile_file` and
# `execute_bashrc_file`).  This is the shell's own startup, not part of the
# integration, so it runs whenever this script is the shell's startup file,
# before the TERM_PROGRAM guard below: a pane whose environment replaces
# TERM_PROGRAM still gets the injected launch, and without this step a
# POSIX-mode login bash would read no startup file at all.
#   - login shell: the system profile, then the first of ~/.bash_profile,
#     ~/.bash_login and ~/.profile that exists
#   - interactive non-login: ~/.bashrc (the system bashrc, a compile-time
#     setting that differs between distributions, was read by bash itself
#     before this script, so it is not read here)
# "Exists" is bash's rule, which is that the open did not fail with "no such
# file": an unreadable file or a directory still ends the search, and bash
# prints an error for it (`.` below prints one too, as `bash: .: <file>: ...`
# where bash's own open prints `bash: <file>: ...`), while a dangling symlink
# does not end it.  Known differences: `-e` is false, so the search goes on,
# where bash's open fails and stops, when the path cannot be resolved for a
# reason other than a missing file: a directory on the path that cannot be
# searched (EACCES), a symlink loop (ELOOP), or a path component that is not a
# directory (ENOTDIR).
#
# The file is chosen first and sourced afterwards, outside any loop, so a
# top-level `break`, `continue` or `return` in a user's file acts as it does
# when bash sources the file itself.  The `~` paths are bash's own: they fall
# back to the password database when HOME is unset.
#
# Errors are not silenced: bash shows startup-file errors and prompts, and after
# `set +o posix` a failing `.` does not abort this script, so our hook install
# is not at risk.  A login shell's logout files are run by bash itself at exit.
#
# While the files are read, __freminal_reading_startup is set (and not
# exported), so that a file which sources this script returns at the top.
__freminal_reading_startup=1
if shopt -q login_shell; then
	__freminal_system_profile=/etc/profile
	if [ -e "${__freminal_system_profile}" ]; then
		# shellcheck disable=SC1090
		. "${__freminal_system_profile}"
	fi
	__freminal_startup_file=""
	if [ -e ~/.bash_profile ]; then
		__freminal_startup_file=~/.bash_profile
	elif [ -e ~/.bash_login ]; then
		__freminal_startup_file=~/.bash_login
	elif [ -e ~/.profile ]; then
		__freminal_startup_file=~/.profile
	fi
	if [ -n "${__freminal_startup_file}" ]; then
		# shellcheck disable=SC1090
		. "${__freminal_startup_file}"
	fi
	unset __freminal_system_profile __freminal_startup_file
else
	if [ -e ~/.bashrc ]; then
		# shellcheck disable=SC1090
		. ~/.bashrc
	fi
fi
unset __freminal_reading_startup

# Guard: only install the integration under Freminal (the startup files above
# are the shell's own and are read either way).  Freminal sets TERM_PROGRAM=freminal at
# spawn (when [shell_integration] set_term_program = true, which is the
# default).  If this script is ever sourced under a different terminal
# (ghostty, wezterm, kitty, iTerm, etc.) — for example because a user
# manually sourced a copy from the shell-integration directory — we must
# not install hooks or emit OSC 133 sequences, since those terminals'
# parsers may treat unrecognised tokens as errors.  Under normal use this
# file is only read by freminal's own bash spawn (as `$ENV` of
# `bash --posix --login`, or as the `--rcfile` of a non-login bash), so this
# guard is purely defensive.
#
# Freminal finds the shell-integration directory at startup:
# `$FREMINAL_RESOURCES_DIR/shell-integration` if set, else a packaged
# `<XDG_DATA_DIRS entry>/freminal/shell-integration`, else the per-user default.
# It uses the first two as shipped and never writes into them; only the
# per-user default (`$XDG_CONFIG_HOME/freminal/shell-integration`, normally
# `~/.config/freminal/shell-integration`, on Linux and the BSDs;
# `~/Library/Application Support/Freminal/shell-integration` on macOS) is
# synced from the scripts bundled in the binary.
if [ "${TERM_PROGRAM:-}" != "freminal" ]; then
	# `return` works when this file is sourced (the normal path) and fails
	# (silenced via redirect) if it was ever exec'd directly; `exit` is the
	# fallback for the exec'd case.  shellcheck cannot statically prove the
	# || branch is reachable.
	# shellcheck disable=SC2317
	return 0 2>/dev/null || exit 0
fi

# Guard: only install hooks once per shell session, even if this file is
# sourced again in the same shell (for example by hand).  The flag is not
# exported: a new bash (`exec bash`, a nested `bash`) is a new session, gets its
# own aid, and runs this file from the top.
if [ -n "${__FREMINAL_SHELL_INTEGRATION_LOADED:-}" ]; then
	# Same dual-mode return as above; `true` is a harmless no-op fallback.
	# shellcheck disable=SC2317
	return 0 2>/dev/null || true
fi
__FREMINAL_SHELL_INTEGRATION_LOADED=1

# The identity every marker carries.  A subshell's `$$` is its parent's, which
# is what we want: the aid names the shell session, not the subshell.
__FREMINAL_AID="freminal-$$"

# The prompt-start and prompt-end markers as they are stored in PS1: the
# literal characters `\[`, `\033`, `\007`, `\]` that bash interprets when it
# draws the prompt.  They are built once here and embedded in PS1 (a `$(...)`
# in PS1 would fork on every prompt).
#
# The private-move-keys option is not written into the marker: the marker holds
# a reference to __FREMINAL_MOVE_OPT, which bash expands each time it draws the
# prompt.  PS1 is often exported, and a child bash that inherits it without
# loading this script (a plain `bash --norc`) has no such variable, so the
# reference expands to nothing and that child asks for the arrow keys it can
# handle.  With `promptvars` off the reference is printed as text, which the
# terminal reads as an option it does not know, so the child gets arrows then
# too.  The variable is deliberately not exported.
__FREMINAL_MOVE_OPT=';freminal_move_keys=1'
export -n __FREMINAL_MOVE_OPT
# shellcheck disable=SC2016
__FREMINAL_MARK_A='\[\033]133;A;aid='"${__FREMINAL_AID}"';cl=line${__FREMINAL_MOVE_OPT}\007\]'
__FREMINAL_MARK_B='\[\033]133;B;aid='"${__FREMINAL_AID}"'\007\]'

# Print the prompt-start marker.  For a caller that has to announce a prompt
# start outside the PS1 wrap.  It carries the same marker as
# __FREMINAL_MARK_A above, with the option's value written out; the two must
# change together.
__freminal_mark_prompt_start() {
	printf '\033]133;A;aid=%s;cl=line%s\007' "${__FREMINAL_AID}" "${__FREMINAL_MOVE_OPT}"
}

# ── Private cursor-move keys ─────────────────────────────────────────────────
# The `freminal_move_keys=1` option on the prompt-start marker tells freminal to
# move the cursor on a click with these two private key sequences (CSI 64976 u
# and CSI 64977 u) instead of the arrow keys.  They are bound to readline's own
# `backward-char` / `forward-char`, which no user binding of Left or Right can
# change, so a click only ever moves the cursor.  Every map the line editor can
# be in is bound.  Errors are discarded: a bash without line editing support
# has nothing to bind.
for __freminal_map in emacs vi-insert vi-command; do
	bind -m "${__freminal_map}" '"\e[64976u": backward-char' 2>/dev/null
	bind -m "${__freminal_map}" '"\e[64977u": forward-char' 2>/dev/null
done
unset __freminal_map

# ── OSC 1338 HISTFILE report ────────────────────────────────────
# Report the shell-evaluated $HISTFILE so freminal can seed the Quick
# Command History Palette with the file the shell will actually read,
# rather than the parent-environment value (which may be unset or stale
# if the user sets HISTFILE inside .bashrc as a shell variable rather
# than exporting it).
#
# The path is sent verbatim — freminal trims trailing whitespace and
# tolerates spaces in paths.  Empty $HISTFILE is suppressed: if it is
# unset, the env-derived loader's default (~/.bash_history) is already
# the right answer.
if [ -n "${HISTFILE:-}" ]; then
	printf '\033]1338;HISTFILE=%s\007' "${HISTFILE}"
fi

# ── sudo keeps TERMINFO (freminal's own wrapper) ───
# sudo's environment reset drops TERMINFO, so programs run under sudo lose
# freminal's terminfo entry.  When $FREMINAL_SHELL_FEATURES (a comma-separated
# list) names the item `sudo` and TERMINFO is set, `sudo` becomes a function
# that runs the real sudo with `--preserve-env=TERMINFO` first.  An edit
# invocation (`-e`, `--edit`, including grouped or after other options) is
# passed through unchanged, because sudo refuses `--preserve-env` with an edit.
# This is freminal's own implementation, written from sudo(8)'s option syntax.
if [[ ",${FREMINAL_SHELL_FEATURES:-}," == *",sudo,"* && -n "${TERMINFO:-}" ]]; then
	# Resolves a long-option name (without the leading dashes) the way sudo
	# does: an exact name wins, otherwise a prefix of exactly one name.  The
	# full name, or nothing for an unknown or ambiguous one, is left in
	# __freminal_sudo_long.
	__freminal_sudo_long_name() {
		local candidate found=""
		local matches=0
		__freminal_sudo_long=""
		for candidate in askpass auth-type background bell chdir chroot close-from command-timeout edit group help host list login login-class no-update non-interactive other-user preserve-env preserve-groups prompt remove-timestamp reset-timestamp role set-home shell stdin type user validate version; do
			if [[ "$candidate" == "$1" ]]; then
				__freminal_sudo_long="$candidate"
				return 0
			fi
			if [[ "$candidate" == "$1"* ]]; then
				matches=$((matches + 1))
				found="$candidate"
			fi
		done
		if [[ "$matches" -eq 1 ]]; then
			__freminal_sudo_long="$found"
		fi
	}

	# Succeeds when the sudo arguments request an edit before the command word.
	__freminal_sudo_is_edit() {
		local word rest letter name
		local takes_value="no"
		for word in "$@"; do
			if [[ "$takes_value" == "yes" ]]; then
				takes_value="no"
				continue
			fi
			if [[ "$takes_value" == "host" ]]; then
				# After a standalone `-h`: the next word is the host unless it is an
				# option or a NAME=value assignment (a path-like word is a host).
				# `[=]*` rather than `=*`, which zsh would try to expand as `=command`.
				takes_value="no"
				case "$word" in
				-*) ;;
				/* | [=]*) continue ;;
				*=*) ;;
				*) continue ;;
				esac
			fi
			case "$word" in
			--)
				return 1
				;;
			--*)
				name="${word#--}"
				name="${name%%=*}"
				__freminal_sudo_long_name "$name"
				case "$__freminal_sudo_long" in
				edit)
					return 0
					;;
				auth-type | chdir | chroot | close-from | command-timeout | group | host | login-class | other-user | prompt | role | type | user)
					# Takes its value from the next word unless given as --name=value.
					if [[ "$word" != *=* ]]; then
						takes_value="yes"
					fi
					;;
				esac
				;;
			-?*)
				rest="${word#-}"
				while [[ -n "$rest" ]]; do
					letter="${rest:0:1}"
					rest="${rest:1}"
					case "$letter" in
					e)
						return 0
						;;
					[aCcDgpRrTtUu])
						# The value is the rest of the word, or the next word.
						if [[ -z "$rest" ]]; then
							takes_value="yes"
						fi
						break
						;;
					h)
						# An optional value: the rest of this word; a standalone `-h`
						# also takes the next word as the host (see above).
						if [[ "$word" == "-h" ]]; then
							takes_value="host"
						fi
						break
						;;
					esac
				done
				;;
			*=*) ;;
			*)
				return 1
				;;
			esac
		done
		return 1
	}

	function sudo {
		if __freminal_sudo_is_edit "$@"; then
			command sudo "$@"
		else
			command sudo --preserve-env=TERMINFO "$@"
		fi
	}
fi

# ── "A command line was submitted" signal (bash 4.4+: PS0) ───────────────────
# The C marker must go out for the user's command, and for nothing else the
# DEBUG trap sees: after an empty line bash still runs PROMPT_COMMAND, and
# other tools' hooks in it are simple commands like any other.  Bash 4.4+
# expands PS0 once for every line it is about to run, in the main shell, and
# not for an empty or comment-only line, so PS0 is an exact signal.  Older bash
# (3.2 on macOS) has no PS0 and falls back to a text match in the trap.
#
# The fragment below sits in PS0 and prints nothing.  `${anchor:0:N}` with a
# non-empty anchor is a substring of length N; N is an arithmetic expansion
# that sets __FREMINAL_SUBMITTED and evaluates to 0, so the result is empty and
# nothing forks.  The assignment happens only when no shell function is running
# (`FUNCNAME` is unset, so `${FUNCNAME+1}` is empty and the sum is 0; unlike
# `${#FUNCNAME[@]}` that test is safe under `set -u`): a prompt framework that
# renders `${PS0@P}` from a function of its own, to show or measure it,
# therefore cannot fake a submission.  One rendered from the top level of a
# PROMPT_COMMAND string can; that is a limit, and costs a spurious C for a later
# hook entry after an empty line.
#
# The fragment is appended to the user's PS0, never replacing it, and
# re-appended from the prompt hook when something later assigned PS0 without
# it.  It holds nothing shell-specific (no pid), so an exported PS0 inherited
# from a parent freminal shell already contains it and is not given a second
# copy.
#
# PS0 is expanded only while the `promptvars` option is on; with it off bash
# prints PS0 as text.  So the prompt hook decides, every cycle, which signal the
# trap uses (`__FREMINAL_SUBMIT_SIGNAL`: `ps0` or `text`) and keeps our fragment
# out of PS0 while it is off, leaving the user's own text as it was.  The option
# is never changed here.
if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; }; then
	__FREMINAL_PS0_SUPPORT=supported
	__FREMINAL_PS0_ANCHOR=x
	# shellcheck disable=SC2016
	__FREMINAL_PS0_FRAGMENT='${__FREMINAL_PS0_ANCHOR:0:$((${FUNCNAME+1}+0?0:(__FREMINAL_SUBMITTED=1),0))}'
else
	__FREMINAL_PS0_SUPPORT=unsupported
fi

# Choose this cycle's submit signal and bring PS0 in line with it: with PS0
# expanded (bash 4.4+, `promptvars` on) the fragment is appended unless PS0
# already holds it; otherwise the signal is `text` and any copy of the fragment
# is removed from PS0.
__freminal_arm_ps0() {
	__FREMINAL_SUBMIT_SIGNAL=text
	[ "${__FREMINAL_PS0_SUPPORT}" = "supported" ] || return 0
	if shopt -q promptvars; then
		__FREMINAL_SUBMIT_SIGNAL=ps0
		case "${PS0:-}" in
		*"${__FREMINAL_PS0_FRAGMENT}"*) ;;
		*) PS0="${PS0:-}${__FREMINAL_PS0_FRAGMENT}" ;;
		esac
	else
		case "${PS0:-}" in
		*"${__FREMINAL_PS0_FRAGMENT}"*) PS0="${PS0//"${__FREMINAL_PS0_FRAGMENT}"/}" ;;
		esac
	fi
}
__freminal_arm_ps0

# ── PROMPT_COMMAND hooks (D marker + OSC 7 cwd; PS1 wrap for A and B) ─────────
# Two entries of PROMPT_COMMAND, both ours:
#
#   __freminal_prompt_command  D marker, OSC 7, per-cycle state, and the hook
#                              upkeep.  Runs just before bash draws the next
#                              prompt.  We capture $? at the very top because
#                              any subsequent command would overwrite it, and
#                              hand it back on return so a hook after us sees
#                              the status it would have seen without us.
#   __freminal_wrap_prompt     Wraps PS1 with the A and B markers.  It must run
#                              LAST: prompt frameworks like oh-my-posh,
#                              Starship and Powerline-shell overwrite PS1 from
#                              their own PROMPT_COMMAND entries, and Starship
#                              wraps the whole existing PROMPT_COMMAND between
#                              its own first and last entries, so a wrap that
#                              ran earlier is replaced.  It reads and changes
#                              nothing but PS1 and returns the status it was
#                              given, so it is invisible to every other hook.
#
# We re-wrap PS1 every cycle (rather than once at startup) for the same
# reason, and `__freminal_rearm_prompt_command` keeps both entries at the end
# of PROMPT_COMMAND, in that order, whatever a framework did to it.
__freminal_prompt_command() {
	local __freminal_exit=$?

	# D marker closes the previous prompt's block.  Freminal pairs it with the
	# block's A by the aid.  `$?` is the previous command's status only when a
	# command ran (C was emitted since the last prompt); after an empty or
	# cancelled line it is stale, so the D carries no exit code.  The first
	# prompt of the session closes nothing.
	if [ "${__FREMINAL_C_EMITTED:-0}" = "1" ]; then
		printf '\033]133;D;%s;aid=%s\007' "${__freminal_exit}" "${__FREMINAL_AID}"
	elif [ -n "${__FREMINAL_PROMPTED:-}" ]; then
		printf '\033]133;D;aid=%s\007' "${__FREMINAL_AID}"
	fi
	__FREMINAL_PROMPTED=1

	# Allow the DEBUG trap to emit exactly one C for the upcoming command, once
	# a command line has been submitted.
	__FREMINAL_C_EMITTED=0
	__FREMINAL_SUBMITTED=0
	__freminal_arm_ps0

	# OSC 7 cwd notification.
	local __freminal_hostname
	__freminal_hostname="$(hostname 2>/dev/null || echo localhost)"
	printf '\033]7;file://%s%s\007' "${__freminal_hostname}" "${PWD}"

	__freminal_rearm_prompt_command

	# Re-arm the C hook every cycle.  bash-preexec (Starship et al.) may have
	# loaded after us, or may re-install its DEBUG dispatcher each prompt and
	# clobber our trap; re-running the installer keeps our `preexec_functions`
	# entry / DEBUG trap in place.  Idempotent.
	__freminal_install_c_hook

	return "${__freminal_exit}"
}

# Wrap PS1 with the A and B markers.  Strip any prior wrap first to avoid
# stacking; `\[...\]` tells readline these sequences are zero-width.  The
# status it was entered with is returned unchanged, so a hook before or after
# it sees the `$?` it would see without us.
__freminal_wrap_prompt() {
	local __freminal_status=$?
	__freminal_strip_ps1_wrap
	PS1="${__FREMINAL_MARK_A}${PS1}${__FREMINAL_MARK_B}"
	return "${__freminal_status}"
}

# Strip any existing freminal A/B wrap from PS1 (defensive: avoids stacking
# wraps if prompt_command runs more than once before re-arm).
#
# PS1 stores the markers as a literal string containing the four-character
# sequences `\[`, `\033`, `\007`, `\]` (bash does NOT mutate PS1 — those
# escapes are only interpreted at draw time by readline / promptvars).  The
# patterns are quoted so every character, including `[` and `]`, matches
# literally; only the exact marker text is removed, never the user's own text.
#
# A wrap in the earlier payload form (`freminal=1;fid=...`, stored with a
# literal `${__FREMINAL_FID_PAYLOAD}` reference) is stripped too.  The load
# guard returns early on a re-source, so this only matters for a new shell that
# inherits an exported PS1 still holding the old wrap (e.g. `exec bash` from a
# shell started by an older freminal).
#
# The stripping stays although freminal itself no longer treats that payload as
# its own: it cleans up text inherited in the user's prompt, whatever the
# terminal accepts.  Left in place, the old wrap would sit around the prompt
# next to the current one and send a stray marker each time it is drawn.
__freminal_strip_ps1_wrap() {
	# shellcheck disable=SC2016
	local old_a='\[\033]133;A;${__FREMINAL_FID_PAYLOAD}\007\]'
	# shellcheck disable=SC2016
	local old_b='\[\033]133;B;${__FREMINAL_FID_PAYLOAD}\007\]'
	__freminal_strip_ps1_marker A
	__freminal_strip_ps1_marker B
	PS1="${PS1//"${old_a}"/}"
	PS1="${PS1//"${old_b}"/}"
}

# Remove every canonical freminal marker of one kind (`A` or `B`) from PS1,
# whatever shell's pid its aid names: a prompt exported by another freminal
# shell (a parent that started this one) carries that shell's aid, and left in
# place it would stack with the wrap this shell adds.  The marker is exactly
# `\[\033]133;<kind>;aid=freminal-<digits>\007\]`; the prompt-start marker also
# carries `;cl=line${__FREMINAL_MOVE_OPT}` after the aid (stored unexpanded,
# see where __FREMINAL_MARK_A is built), and a prompt exported by a shell
# started by an older freminal has it without, so both forms of `A` go.
# Anything else, a look-alike aid included, stays.  Written with plain pattern
# removal so it runs on bash 3.2.
__freminal_strip_ps1_marker() {
	local head='\[\033]133;'"$1"';aid=freminal-'
	local tail='\007\]'
	local tail_cl='\007\]'
	if [ "$1" = A ]; then
		# shellcheck disable=SC2016
		tail_cl=';cl=line${__FREMINAL_MOVE_OPT}\007\]'
	fi
	local kept="" before rest digits after
	local remaining="${PS1}"
	while :; do
		case "${remaining}" in
		*"${head}"*) ;;
		*) break ;;
		esac
		before="${remaining%%"${head}"*}"
		rest="${remaining#*"${head}"}"
		digits="${rest%%[!0123456789]*}"
		after="${rest#"${digits}"}"
		kept="${kept}${before}"
		if [ -n "${digits}" ] && [ "${after#"${tail_cl}"}" != "${after}" ]; then
			remaining="${after#"${tail_cl}"}"
		elif [ -n "${digits}" ] && [ "${after#"${tail}"}" != "${after}" ]; then
			remaining="${after#"${tail}"}"
		else
			kept="${kept}${head}"
			remaining="${rest}"
		fi
	done
	PS1="${kept}${remaining}"
}

# Succeeds when PS1 still carries the A and B markers this shell added.
__freminal_ps1_is_wrapped() {
	case "${PS1}" in
	*"${__FREMINAL_MARK_A}"*"${__FREMINAL_MARK_B}"*) return 0 ;;
	esac
	return 1
}

# Keep our entries in PROMPT_COMMAND in order and where they work: the main
# hook, and the wrap after whatever sets PS1.
#
# Whether anything runs after the wrap and replaces PS1 is learned from PS1
# itself: when PS1 reaches this hook without our markers, an entry after the
# wrap (or nobody yet, on the first cycle) wrote it, so the wrap is moved to the
# very end.  When PS1 arrives wrapped the order already works and is left
# alone, which matters to frameworks that keep their own entry last (such as
# bash-preexec, whose closing entry would otherwise be moved over again every
# prompt).
#
# An array (bash 5.1+) has the main hook moved to its end every cycle, as it
# always was; a string keeps the main hook where it is (a string cannot be
# reordered reliably) and moves only the wrap.  An element of an array may hold
# several entries (a framework that joined the old string into one), so ours are
# cut out of the elements by __freminal_cut_entry rather than compared whole.
__freminal_rearm_prompt_command() {
	if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" =~ "declare -a" ]]; then
		local element i new=() move_wrap=yes
		if __freminal_ps1_is_wrapped; then
			move_wrap=no
			case "${PROMPT_COMMAND[*]}" in
			*__freminal_wrap_prompt*) ;;
			*) move_wrap=yes ;;
			esac
		fi
		for element in "${PROMPT_COMMAND[@]}"; do
			__freminal_cut_entry "${element}" __freminal_prompt_command
			i="${__freminal_cut_result}"
			if [ "${move_wrap}" = "yes" ]; then
				__freminal_cut_entry "${i}" __freminal_wrap_prompt
				i="${__freminal_cut_result}"
			fi
			if [ -n "${i//[[:space:];]/}" ]; then
				new+=("${i}")
			fi
		done
		new+=(__freminal_prompt_command)
		if [ "${move_wrap}" = "yes" ]; then
			new+=(__freminal_wrap_prompt)
		fi
		PROMPT_COMMAND=("${new[@]}")
	else
		case "${PROMPT_COMMAND-}" in
		*__freminal_wrap_prompt*)
			__freminal_ps1_is_wrapped || __freminal_wrap_entry_last
			;;
		*) __freminal_wrap_entry_last ;;
		esac
	fi
}

# Set `__freminal_cut_result` to the string $1 with every whole occurrence of
# the entry $2 cut out.  Entries are separated by `;` or a newline; an
# occurrence is whole when only blanks lie between it and the separators (or an
# end of the string) on both sides, so `x__freminal_wrap_prompt` and
# `__freminal_wrap_prompt_x` stay.  An occurrence goes together with one
# neighbouring separator; no other text is touched.  Pure parameter expansion,
# for bash 3.2.
__freminal_cut_entry() {
	local pc="$1" entry="$2"
	local newline=$'\n'
	local kept before after lead trail
	kept=""
	while :; do
		case "${pc}" in
		*"${entry}"*) ;;
		*) break ;;
		esac
		before="${pc%%"${entry}"*}"
		after="${pc#*"${entry}"}"
		lead="${kept}${before}"
		lead="${lead%"${lead##*[![:blank:]]}"}"
		trail="${after#"${after%%[![:blank:]]*}"}"
		if { [ -z "${lead}" ] || [ "${lead: -1}" = ";" ] || [ "${lead: -1}" = "${newline}" ]; } &&
			{ [ -z "${trail}" ] || [ "${trail:0:1}" = ";" ] || [ "${trail:0:1}" = "${newline}" ]; }; then
			before="${before%"${before##*[![:blank:]]}"}"
			kept="${kept}${before}"
			if [ -n "${trail}" ]; then
				# Drop the separator that followed it.
				after="${trail:1}"
			else
				# It was the last entry: drop the separator before it.
				after=""
				kept="${kept%[;"${newline}"]}"
			fi
			pc="${after}"
		else
			kept="${kept}${before}${entry}"
			pc="${after}"
		fi
	done
	__freminal_cut_result="${kept}${pc}"
}

# Make `__freminal_wrap_prompt` the last entry of a string PROMPT_COMMAND: if the
# string already ends with it as a whole entry, leave it alone; otherwise cut
# every occurrence out (see __freminal_cut_entry) and append it on a new line.
__freminal_wrap_entry_last() {
	local entry=__freminal_wrap_prompt
	local pc="${PROMPT_COMMAND-}"
	local newline=$'\n'
	local before lead trail

	# Drop trailing whitespace and `;` (they separate nothing).
	while :; do
		trail="${pc%[[:space:];]}"
		[ "${trail}" = "${pc}" ] && break
		pc="${trail}"
	done

	# Already last?  The entry must be the whole final entry.
	if [ "${pc%"${entry}"}" != "${pc}" ]; then
		before="${pc%"${entry}"}"
		before="${before%"${before##*[![:blank:]]}"}"
		lead="${before: -1}"
		if [ -z "${before}" ] || [ "${lead}" = ";" ] || [ "${lead}" = "${newline}" ]; then
			return 0
		fi
	fi

	__freminal_cut_entry "${pc}" "${entry}"
	pc="${__freminal_cut_result}"

	# PROMPT_COMMAND is a string here: arrays are handled by the caller.
	# shellcheck disable=SC2178
	if [ -n "${pc}" ]; then
		PROMPT_COMMAND="${pc}${newline}${entry}"
	else
		PROMPT_COMMAND="${entry}"
	fi
}

# Append our hooks to PROMPT_COMMAND rather than replacing it, the wrap last.
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" =~ "declare -a" ]]; then
	PROMPT_COMMAND+=(__freminal_prompt_command)
else
	if [ -n "${PROMPT_COMMAND:-}" ]; then
		PROMPT_COMMAND="${PROMPT_COMMAND};__freminal_prompt_command"
	else
		PROMPT_COMMAND="__freminal_prompt_command"
	fi
fi
__freminal_rearm_prompt_command

# ── C marker (command execution start) ───────────────────────────────────────
# C must fire once, just before the user's command runs, carrying the same aid
# as the A/B markers of the prompt the user just submitted.  freminal computes the
# command's duration from C->D, so a missing C makes the duration fall back
# to the prompt-start time (A->D) — which over-reports by however long the
# user sat at the prompt.
#
# We emit C from a DEBUG trap that we OWN and re-arm every prompt cycle.
#
# Why not bash-preexec's `preexec_functions`?  It is a third-party script the
# user may not have loaded at all, and one that is loaded dispatches from its
# own DEBUG trap and PROMPT_COMMAND entries, which the user or another
# framework can displace.  (bash-preexec 0.7.0 does fire in both launches,
# the login bash started with `--posix` and the `--rcfile` one.)  A trap owned
# here, with the PS0 "submitted" signal and the guards below, works the same
# with or without a framework, and composes in front of whatever trap exists.
#
# Why re-arm every cycle?  Prompt frameworks (Starship via bash-preexec,
# WezTerm) install their own DEBUG trap on the first prompt, clobbering ours.
# `__freminal_prompt_command` re-arms itself to the END of PROMPT_COMMAND and
# calls `__freminal_install_c_hook` from there, so our re-install runs AFTER
# any framework's install each cycle and composes our handler in front of
# whatever DEBUG trap currently exists.
__freminal_emit_c() {
	__FREMINAL_C_EMITTED=1
	printf '\033]133;C;aid=%s\007' "${__FREMINAL_AID}"
}

# The DEBUG trap fires before every simple command, so it needs guards:
#   1. During tab-completion ($COMP_LINE is set).
#   2. Inside a `bind -x` handler ($READLINE_LINE is set), such as a fuzzy
#      finder's key binding: it runs under DEBUG but is not a submitted command.
#   3. When $BASH_COMMAND is empty.
#   4. When the command is one of our own internal helpers, or belongs to
#      bash-preexec, WezTerm or Starship by name, or is a `return` (bash 3.2
#      runs DEBUG for the `return` that ends a hook function).
#   5. Before the first prompt, and between a command's C and the next prompt:
#      only the prompt hook arms C (it sets the flag to exactly 0), so a line of
#      an rc file run after this script is sourced gets none, and a command
#      fires one C however many simple commands it runs.
#   6. Before a command line has been submitted.  Other tools' prompt hooks
#      (direnv's, for example) run before ours after an empty line and must not
#      look like a command.  On bash 4.4+ the PS0 signal decides this exactly
#      (see "A command line was submitted" above).  Older bash has no PS0, so
#      the command is compared with the entries of PROMPT_COMMAND instead,
#      checked only when C would otherwise be emitted so the cost is bounded;
#      that match has the limits described at
#      `__freminal_is_prompt_command_entry`.
#   7. Inside a shell function.  `set -T` (functrace) and `shopt -s extdebug`
#      make DEBUG fire inside functions too, including our own prompt hook and
#      other tools' PROMPT_COMMAND functions, which would each look like a
#      command.  A command line's C belongs to its first top-level command, and
#      that command (a function call included) runs the trap before the
#      function body does.  FUNCNAME[0] is this handler; FUNCNAME[1] is unset at
#      an interactive top level and `main` at a script's, and names the caller
#      (a function, or `source`) otherwise.
#
# Nothing in the trap forks: it uses parameter expansion only.
__freminal_debug_trap() {
	case "${FUNCNAME[1]:-main}" in
	main) ;;
	*) return 0 ;;
	esac
	[ -n "${COMP_LINE+x}" ] && return 0
	[ -n "${READLINE_LINE+x}" ] && return 0
	[ -z "${BASH_COMMAND:-}" ] && return 0
	case "${BASH_COMMAND}" in
	__freminal_* | __bp_* | __wezterm_* | starship_* | return | return\ *) return 0 ;;
	esac
	[ "${__FREMINAL_C_EMITTED:-}" = "0" ] || return 0
	if [ "${__FREMINAL_SUBMIT_SIGNAL}" = "ps0" ]; then
		[ "${__FREMINAL_SUBMITTED:-}" = "1" ] || return 0
	else
		__freminal_is_prompt_command_entry && return 0
	fi
	__FREMINAL_C_EMITTED=1
	__freminal_emit_c
}

# Sets `__freminal_trimmed` to $1 without leading and trailing whitespace.
__freminal_trim() {
	__freminal_trimmed="${1#"${1%%[![:space:]]*}"}"
	__freminal_trimmed="${__freminal_trimmed%"${__freminal_trimmed##*[![:space:]]}"}"
}

# Succeeds when $BASH_COMMAND, trimmed, equals one whole entry of
# PROMPT_COMMAND: every element (a string, or an array on bash 5.1+) split on
# `;` and newlines, each piece trimmed.  The match is textual, so it covers
# the simple commands such hooks are made of (`_direnv_hook`,
# `starship_precmd`, `hook arg`).  A compound entry such as
# `if ...; then ...; fi` is not matched, and a user command typed exactly like
# an entry gets no C.  Used only on bash older than 4.4; later versions know
# exactly when a line was submitted (PS0) and these limits do not apply.
__freminal_is_prompt_command_entry() {
	local element rest entry
	local newline=$'\n'
	__freminal_trim "${BASH_COMMAND}"
	local command="${__freminal_trimmed}"
	for element in "${PROMPT_COMMAND[@]}"; do
		rest="${element//"${newline}"/;}"
		while [ -n "${rest}" ]; do
			entry="${rest%%;*}"
			if [ "${entry}" = "${rest}" ]; then
				rest=""
			else
				rest="${rest#*;}"
			fi
			__freminal_trim "${entry}"
			if [ -n "${__freminal_trimmed}" ] && [ "${__freminal_trimmed}" = "${command}" ]; then
				return 0
			fi
		done
	done
	return 1
}

# Install (or re-install) our DEBUG trap, composing IN FRONT of any existing
# DEBUG trap (e.g. bash-preexec's dispatcher) so both run.  Idempotent: if our
# handler is already the leading command, do nothing.  Re-armed every prompt
# cycle from `__freminal_prompt_command`.
__freminal_install_c_hook() {
	local __freminal_existing
	__freminal_existing="$(trap -p DEBUG 2>/dev/null)"
	case "${__freminal_existing}" in
	"trap -- '__freminal_debug_trap"*) return 0 ;; # already leading
	esac
	if [ -n "${__freminal_existing}" ]; then
		# Strip `trap -- '` prefix and `' DEBUG` suffix to recover the command.
		local __freminal_cmd="${__freminal_existing#trap -- \'}"
		__freminal_cmd="${__freminal_cmd%\' DEBUG}"
		# shellcheck disable=SC2064
		trap "__freminal_debug_trap; ${__freminal_cmd}" DEBUG
	else
		trap '__freminal_debug_trap' DEBUG
	fi
}

__freminal_install_c_hook
