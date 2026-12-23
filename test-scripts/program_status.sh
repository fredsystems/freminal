#!/usr/bin/env bash
#
# Manual exerciser for program-status attention (OSC 7501).
#
# Run it INSIDE a freminal window with this in your config:
#
#   [notifications]
#   enabled = true
#   routing_program_done = "system"        # done is disabled by default
#   program_status_attention = "blocked_or_error"
#
# The script waits for a countdown so you can leave the pane (switch to
# another tab, focus another window, minimise the window or change
# workspace), then reports every blocked kind, then done, error, a repeated
# state and clear. Watch for:
#
#   - a notification per transition, at most one every 10 seconds for this
#     pane (the script waits 11 seconds between steps, so each one fires);
#   - the title naming the program ("demo: has a question" and so on) and the
#     body ending "In tab N, pane M";
#   - the window being flagged for attention (taskbar, dock or urgent
#     workspace, depending on the system);
#   - the tab badge: a question mark, a shield, a padlock, a hand, then a
#     check, then an error mark;
#   - the repeated report raising nothing.
#
# Usage:
#   test-scripts/program_status.sh [--countdown SECONDS] [--interval SECONDS]
#
# The protocol is specified at
# https://www.superlogical.com/rex/docs/build/program-status (kitty's page,
# https://sw.kovidgoyal.net/kitty/misc-protocol/#reporting-the-status-of-a-program,
# describes kitty's support), and the behaviour freminal follows is recorded in
# Documents/KITTY_PROTOCOL_REFERENCE.md.

set -euo pipefail

COUNTDOWN=10
INTERVAL=11
APP=demo
ID=exerciser

while [ $# -gt 0 ]; do
    case "$1" in
        --countdown)
            COUNTDOWN="${2:?--countdown needs a number of seconds}"
            shift 2
            ;;
        --interval)
            INTERVAL="${2:?--interval needs a number of seconds}"
            shift 2
            ;;
        -h | --help)
            sed -n '2,/^set -euo/p' "$0" | sed '$d'
            exit 0
            ;;
        *)
            printf 'unknown argument: %s\n' "$1" >&2
            exit 2
            ;;
    esac
done

b64() {
    printf '%s' "$1" | base64 | tr -d '\n'
}

# report STATE [KEY=VALUE ...]: send one report for the exerciser's record, or
# for the record named by REPORT_ID when it is set.
report() {
    local state="$1"
    shift
    local body="state=${state}:app=${APP}:id=${REPORT_ID:-$ID}"
    local pair
    for pair in "$@"; do
        body="${body}:${pair}"
    done
    printf '\033]7501;%s\007' "$body"
}

step() {
    printf '\n== %s\n' "$1"
}

wait_between() {
    local left="$INTERVAL"
    while [ "$left" -gt 0 ]; do
        printf '\r   next step in %2d s ' "$left"
        sleep 1
        left=$((left - 1))
    done
    printf '\r%s\r' '                          '
}

printf 'Program status exerciser. Leave this pane now: switch tab, focus another\n'
printf 'window, minimise, or change workspace.\n'
left="$COUNTDOWN"
while [ "$left" -gt 0 ]; do
    printf '\r   starting in %2d s ' "$left"
    sleep 1
    left=$((left - 1))
done
printf '\r%s\r' '                          '

step 'working (no notification expected)'
report working progress=40
wait_between

step 'blocked: permission'
report blocked kind=permission "title=$(b64 'Run a command')" "msg=$(b64 'Allow cargo build?')"
wait_between

step 'blocked: question'
report blocked kind=question "title=$(b64 'Which target?')" "msg=$(b64 'Debug or release?')"
wait_between

step 'blocked: auth'
report blocked kind=auth "title=$(b64 'Sign in')" "msg=$(b64 'Open the browser to continue')"
wait_between

step 'blocked: no kind'
report blocked "msg=$(b64 'Waiting for you')"
wait_between

step 'done (notifies only if routing_program_done is not disabled)'
report 'done' "msg=$(b64 'Build finished')"
wait_between

step 'error'
report error "msg=$(b64 'Build failed')"
wait_between

step 'error again, new message (a repeat: no notification expected)'
report error "msg=$(b64 'Build failed, a second report')"
wait_between

step 'two child records at once, one blocked and one failed (only blocked is expected: it ranks higher)'
REPORT_ID="${ID}/a" report blocked kind=question "msg=$(b64 'Blocked and failed together')"
REPORT_ID="${ID}/b" report error "msg=$(b64 'Blocked and failed together')"
wait_between

step 'clear'
report clear

printf '\nDone. Switch back to this pane; badges for done and error go away when you do.\n'
