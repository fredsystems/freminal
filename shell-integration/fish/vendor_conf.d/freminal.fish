# freminal-shell-integration v9
#
# Freminal fish integration — installed under `vendor_conf.d/` and loaded
# automatically by fish when Freminal prepends our resources directory to
# $XDG_DATA_DIRS.  See `freminal-terminal-emulator/src/io/pty.rs::run_terminal`
# for the spawn site and Documents/DESIGN_DECISIONS.md ("Shell Integration
# Architecture") for the rationale.
#
# Emits OSC 133 (FinalTerm/FTCS) prompt + command markers and OSC 7 cwd
# updates so Freminal can render command blocks, exit-status gutters, and
# command-aware navigation.  The markers are canonical OSC 133 and each one
# carries the option `aid=freminal-<pid>` (`<pid>` is `$fish_pid`), which is
# how Freminal recognises them as its own.
#
# This file is overwritten on every freminal launch — do NOT edit it.
# To opt out, set `[shell_integration] set_term_program = false` in
# ~/.config/freminal/config.toml.

# Give back the XDG_DATA_DIRS that Freminal changed to get this file loaded.
#
# Freminal prepends its resources directory to $XDG_DATA_DIRS and records what
# it changed in two sentinels: __FREMINAL_FISH_DATA_DIR (the directory it added)
# and __FREMINAL_FISH_XDG_DATA_DIRS (the user's value, present only when the
# user had one, even an empty one).  A child process must not inherit
# Freminal's directory, and a nested fish must start as it would without
# Freminal, so the value is put back and both sentinels are removed.
#
# This runs before the guard below, so it happens whatever TERM_PROGRAM says
# (set_term_program = false, or another terminal's value) and in a fish that is
# not interactive.
#
# fish works out its vendor directories once, before any conf.d file runs, so
# restoring the value now cannot stop fish from loading the rest of its vendor
# snippets.  A user or system conf.d snippet runs before the vendor snippets and
# may have changed the value since Freminal set it.  When the value is still
# exactly what Freminal set, the saved original is restored; otherwise only
# Freminal's entry is taken out and the later change is kept.
if set -q __FREMINAL_FISH_DATA_DIR
    function __freminal_restore_xdg_data_dirs
        set -l entry $__FREMINAL_FISH_DATA_DIR
        set -l rest /usr/local/share:/usr/share
        if test -n "$__FREMINAL_FISH_XDG_DATA_DIRS"
            set rest $__FREMINAL_FISH_XDG_DATA_DIRS
        end
        # The value is joined and split through `read -z`, never a command
        # substitution: a substitution splits its output on newlines, which
        # would alter a directory whose name contains one.
        set -l current ''
        set -l parts $XDG_DATA_DIRS
        if test (count $parts) -gt 0
            set -l first $parts[1]
            set -e parts[1]
            printf '%s' $first :$parts | read -z current
        end
        if test "$current" = "$entry:$rest"
            if set -q __FREMINAL_FISH_XDG_DATA_DIRS
                set -gx XDG_DATA_DIRS "$__FREMINAL_FISH_XDG_DATA_DIRS"
            else
                set -eg XDG_DATA_DIRS
            end
        else
            # Splits on ':', so a resources path containing ':' is not
            # supported (such a path cannot be an XDG_DATA_DIRS entry anyway).
            set -l items
            printf '%s' $current | read -z -d : -a items
            # `read` yields nothing for an empty value; a variable set to the
            # empty string is one empty item, and an erased one is none.
            if test (count $items) -eq 0; and test (count $XDG_DATA_DIRS) -gt 0
                set items ''
            end
            set -l at (contains -i -- $entry $items)
            if test -n "$at"
                set -e items[$at[1]]
            end
            if test (count $items) -gt 0
                set -l joined ''
                set -l first $items[1]
                set -e items[1]
                printf '%s' $first :$items | read -z joined
                set -gx XDG_DATA_DIRS "$joined"
            else
                set -eg XDG_DATA_DIRS
            end
        end
    end
    __freminal_restore_xdg_data_dirs
    functions -e __freminal_restore_xdg_data_dirs
end
set -eg __FREMINAL_FISH_DATA_DIR
set -eg __FREMINAL_FISH_XDG_DATA_DIRS

# Guards: only run under Freminal, and only once per shell session.
#
# Freminal sets TERM_PROGRAM=freminal at spawn (when
# [shell_integration] set_term_program = true, which is the default).
# Because vendor_conf.d is loaded by every fish session that sees our
# XDG_DATA_DIRS prepend, we must bail under other terminals so we don't
# install hooks or emit OSC 133 sequences they may mis-parse.
#
# IMPORTANT: vendor_conf.d files are sourced into the user's fish
# process, so `exit` here would kill the user's shell — not just skip
# this file.  We use `return` from inside a wrapper function to abort
# script loading without terminating fish.
function __freminal_should_init
    test "$TERM_PROGRAM" = "freminal"; and not set -q __freminal_shell_integration_loaded
end

if __freminal_should_init
    functions -e __freminal_should_init
    set -g __freminal_shell_integration_loaded 1

    # The identity every marker carries.
    set -g __freminal_aid "freminal-$fish_pid"

    # How click-to-move is asked for, by fish version.  The version is the first
    # argument (the running fish's `$version` by default); one that does not
    # start with `<major>.<minor>` is treated as unknown.  Only fish builtins, so
    # it works on fish 3 too.  Prints one of:
    #   native       fish 4.1 and later place the cursor on a click themselves
    #   commandline  fish 3.1 to 4.0.x: the script's cluster-aware `commandline -C`
    #                functions below
    #   none         anything older (fish before 3.1 installs its default key
    #                bindings after `vendor_conf.d` and erases ours), or a
    #                version that cannot be read
    function __freminal_move_variant
        set -l ver $version
        if set -q argv[1]
            set ver $argv[1]
        end
        set -l parts (string match -r '^(\d+)\.(\d+)' -- $ver)
        if test (count $parts) -ne 3
            echo none
            return
        end
        set -l major $parts[2]
        set -l minor $parts[3]
        if test $major -gt 4; or begin
                test $major -eq 4; and test $minor -ge 1
            end
            echo native
        else if test $major -eq 4; or begin
                test $major -eq 3; and test $minor -ge 1
            end
            echo commandline
        else
            echo none
        end
    end

    # The option on the prompt-start marker that asks freminal for click-to-move:
    # `click_events=1` from fish 4.1, which then places the cursor itself on a
    # click; `cl=line;freminal_move_keys=1` where the private move keys can be
    # bound (fish 3.1 to 4.0.x), and `cl=line` before that, where freminal sends
    # the arrow keys.  The version is the first argument, as above.
    function __freminal_click_option
        switch (__freminal_move_variant $argv)
            case native
                echo click_events=1
            case commandline
                echo cl=line\;freminal_move_keys=1
            case '*'
                echo cl=line
        end
    end

    # The move-only key actions of the `commandline` variant.  Each key moves the
    # cursor over one glyph (a grapheme cluster, `\X`), the unit freminal counts
    # when it works out how many keys a click needs: a letter with its combining
    # accent, or a ZWJ emoji sequence, is one key.  fish's own
    # `backward-char-passive` and `forward-char-passive` (4.0 only) move by code
    # point, which is why they are not used.  The position is clamped to the
    # buffer at both ends: an out-of-range position is an error.
    #
    # `commandline -b` prints one element per line, so the buffer is collected
    # with `string collect -N` into one string that keeps its newlines;
    # `commandline` adds one trailing newline of its own, which is not in the
    # buffer.  `string sub` prints its result with a newline of its own, and
    # a command substitution splits that on newlines, so the pieces are joined
    # again with `\n`.  A match that is a newline reads back as an empty element.
    function __freminal_cursor_left
        set -l pos (commandline -C)
        if test $pos -le 0
            return
        end
        set -l buffer (commandline -b | string collect -N)
        if test (count $buffer) -eq 0
            return
        end
        set -l before (string join \n -- (string sub -l $pos -- $buffer[1]))
        set -l clusters (string match -ra '\X' -- $before)
        set -l step 1
        if test (count $clusters) -gt 0; and test -n "$clusters[-1]"
            set step (string length -- $clusters[-1])
        end
        if test $step -gt $pos
            set step $pos
        end
        commandline -C (math $pos - $step)
    end

    function __freminal_cursor_right
        set -l pos (commandline -C)
        set -l buffer (commandline -b | string collect -N)
        if test (count $buffer) -eq 0
            return
        end
        set -l length (math (string length -- $buffer[1]) - 1)
        if test $pos -ge $length
            return
        end
        set -l after (string join \n -- (string sub -s (math $pos + 1) -l (math $length - $pos) -- $buffer[1]))
        set -l first (string match -r '^\X' -- $after)
        set -l step 1
        if test (count $first) -gt 0; and test -n "$first[1]"
            set step (string length -- $first[1])
        end
        if test (math $pos + $step) -gt $length
            set step (math $length - $pos)
        end
        commandline -C (math $pos + $step)
    end

    # Binds the private cursor-move keys (CSI 64976 u and CSI 64977 u) to the
    # move-only functions above for the `commandline` variant (the others bind
    # nothing), in every key mode.  A click then only moves the cursor, whatever
    # the user bound to Left and Right.
    function __freminal_bind_move_keys
        set -l left
        set -l right
        switch $argv[1]
            case commandline
                set left __freminal_cursor_left
                set right __freminal_cursor_right
            case '*'
                return 0
        end
        for mode in default insert visual replace replace_one
            bind -M $mode \e\[64976u $left
            bind -M $mode \e\[64977u $right
        end
    end

    set -g __freminal_click_opt (__freminal_click_option)
    __freminal_bind_move_keys (__freminal_move_variant)

    # Print the prompt-start marker.
    function __freminal_mark_prompt_start
        printf '\033]133;A;aid=%s;%s\007' $__freminal_aid $__freminal_click_opt
    end

    # ── fish_prompt event (A and B markers) ──────────────────────────────────
    # fish_prompt event handlers fire BEFORE the user's fish_prompt function
    # body executes.  vendor_conf.d guarantees we're registered before user
    # themes (Tide, Starship, etc.) get a chance to install their own handlers.
    #
    # fish emits no fish_preexec/fish_postexec for an empty
    # command line, so the previous prompt's block would stay open and the next
    # A would look like a redraw.  When a prompt was already sent and no command
    # started since, close that block first with a D that has no exit code (the
    # command did not run to completion).
    function __freminal_fish_prompt --on-event fish_prompt
        if set -q __freminal_prompted; and not set -q __freminal_command_ran
            printf '\033]133;D;aid=%s\007' $__freminal_aid
        end
        set -e __freminal_command_ran
        set -g __freminal_prompted 1
        __freminal_mark_prompt_start
        # We cannot inject B between the prompt text and the user's typed input
        # without overriding fish_prompt itself (which would conflict with user
        # themes).  Emitting B immediately after A still allows Freminal to
        # bracket the prompt region; user input still follows visually.
        printf '\033]133;B;aid=%s\007' $__freminal_aid
    end

    # ── fish_preexec event (C marker) ────────────────────────────────────────
    # C marks the start of command execution; it carries the same aid as the
    # A/B markers of the prompt the user just submitted.
    function __freminal_fish_preexec --on-event fish_preexec
        set -g __freminal_command_ran 1
        printf '\033]133;C;aid=%s\007' $__freminal_aid
    end

    # ── fish_postexec event (D marker + OSC 7 cwd) ───────────────────────────
    # D closes this command's block.  Freminal pairs it with the command's A
    # by the aid.
    function __freminal_fish_postexec --on-event fish_postexec
        set -l __freminal_exit $status
        printf '\033]133;D;%s;aid=%s\007' $__freminal_exit $__freminal_aid
        set -l __freminal_hostname (hostname 2>/dev/null; or echo localhost)
        printf '\033]7;file://%s%s\007' $__freminal_hostname $PWD
    end

    # ── sudo keeps TERMINFO (freminal's own wrapper) ─
    # sudo's environment reset drops TERMINFO, so programs run under sudo lose
    # freminal's terminfo entry.  When $FREMINAL_SHELL_FEATURES (a comma-separated
    # list) names the item `sudo`, TERMINFO is set and no `sudo` function or
    # alias exists yet, `sudo` becomes a function that runs the real sudo with
    # `--preserve-env=TERMINFO` first.  An edit invocation (`-e`, `--edit`,
    # including grouped or after other options) is passed through unchanged,
    # because sudo refuses `--preserve-env` with an edit.  This is freminal's
    # own implementation, written from sudo(8)'s option syntax.
    if contains -- sudo (string split -- , "$FREMINAL_SHELL_FEATURES"); and test -n "$TERMINFO"; and not functions -q sudo
        # Prints the full name of a long sudo option (given without the leading
        # dashes) the way sudo resolves it: an exact name wins, otherwise a prefix
        # of exactly one name.  Prints nothing for an unknown or ambiguous one.
        function __freminal_sudo_long_name
            test -n "$argv[1]"; or return 0
            set -l length (string length -- "$argv[1]")
            set -l matches
            for candidate in askpass auth-type background bell chdir chroot close-from command-timeout edit group help host list login login-class no-update non-interactive other-user preserve-env preserve-groups prompt remove-timestamp reset-timestamp role set-home shell stdin type user validate version
                if test "$candidate" = "$argv[1]"
                    echo $candidate
                    return 0
                end
                set -l head (string sub --length $length -- $candidate)
                if test "$head" = "$argv[1]"
                    set -a matches $candidate
                end
            end
            if test (count $matches) -eq 1
                echo $matches[1]
            end
        end

        # Succeeds when the sudo arguments request an edit before the command word.
        function __freminal_sudo_is_edit
            set -l takes_value no
            for word in $argv
                if test $takes_value = yes
                    set takes_value no
                    continue
                end
                if test $takes_value = host
                    # After a standalone `-h`: the next word is the host unless it is an
                    # option or a NAME=value assignment (a path-like word is a host).
                    set takes_value no
                    switch "$word"
                        case '-*'
                        case '/*' '=*'
                            continue
                        case '*=*'
                        case '*'
                            continue
                    end
                end
                switch "$word"
                    case --
                        return 1
                    case '--*'
                        set -l name (string replace -r -- '^--([^=]*).*' '$1' "$word")
                        set -l long (__freminal_sudo_long_name "$name")
                        switch "$long"
                            case edit
                                return 0
                            case auth-type chdir chroot close-from command-timeout group host login-class other-user prompt role type user
                                # Takes its value from the next word unless given as --name=value.
                                if not string match -q -- '*=*' "$word"
                                    set takes_value yes
                                end
                        end
                    case -
                        return 1
                    case '-*'
                        set -l rest (string sub --start 2 -- "$word")
                        while test -n "$rest"
                            set -l letter (string sub --length 1 -- "$rest")
                            set rest (string sub --start 2 -- "$rest")
                            switch $letter
                                case e
                                    return 0
                                case a C c D g p R r T t U u
                                    # The value is the rest of the word, or the next word.
                                    if test -z "$rest"
                                        set takes_value yes
                                    end
                                    break
                                case h
                                    # An optional value: the rest of this word; a standalone `-h`
                                    # also takes the next word as the host (see above).
                                    if test "$word" = -h
                                        set takes_value host
                                    end
                                    break
                            end
                        end
                    case '*=*'
                    case '*'
                        return 1
                end
            end
            return 1
        end

        function sudo -d "freminal: keep TERMINFO across sudo"
            if __freminal_sudo_is_edit $argv
                command sudo $argv
            else
                command sudo --preserve-env=TERMINFO $argv
            end
        end
    end

    # ── OSC 1338 HISTFILE report ────────────────────────────────
    # Report fish's history file path on the FIRST prompt cycle so freminal
    # can seed the Quick Command History Palette with the file fish actually
    # uses.
    #
    # vendor_conf.d files load BEFORE config.fish, so emitting at file-load
    # time would miss user overrides of $XDG_DATA_HOME or $fish_history.
    # Delaying until fish_prompt guarantees config.fish has run.  The handler
    # erases itself after firing so subsequent prompts pay no cost.
    #
    # Fish stores history at:
    #   ${XDG_DATA_HOME:-$HOME/.local/share}/fish/${fish_history:-fish}_history
    function __freminal_emit_histfile_once --on-event fish_prompt
        functions -e __freminal_emit_histfile_once
        set -l __freminal_session fish
        if set -q fish_history; and test -n "$fish_history"
            set __freminal_session $fish_history
        end
        set -l __freminal_base "$HOME/.local/share"
        if set -q XDG_DATA_HOME; and test -n "$XDG_DATA_HOME"
            set __freminal_base "$XDG_DATA_HOME"
        end
        printf '\033]1338;HISTFILE=%s/fish/%s_history\007' "$__freminal_base" "$__freminal_session"
    end
else
    functions -e __freminal_should_init
end
