#!/usr/bin/env bash
#
# Manual exerciser for kitty's text sizing protocol (OSC 66).
#
# Run it inside a terminal that is at least 80 columns by 30 rows, once in
# freminal and once in kitty 0.51.1, and compare the two screens section by
# section. Each section clears the screen, prints a short heading saying what
# to look for (and where freminal deliberately differs from kitty), draws the
# test, then waits for Enter.
#
# Usage:
#   test-scripts/text_sizing.sh [--no-pause] [--no-clear] [SECTION...]
#
# The protocol is documented at
# https://sw.kovidgoyal.net/kitty/text-sizing-protocol/ and the behaviour
# freminal follows is recorded in Documents/KITTY_PROTOCOL_REFERENCE.md.

set -euo pipefail

PAUSE=yes
CLEAR=yes
ROWS=24
COLS=80
HEAD_LINES=0
SECTIONS=()
SAVED_STTY=''

# Byte sequences are spelled out so the script does not depend on the locale.
COMBINING_ACUTE=$'\xcc\x81'                           # U+0301
VS15=$'\xef\xb8\x8e'                                  # U+FE0E
VS16=$'\xef\xb8\x8f'                                  # U+FE0F
WATCH=$'\xe2\x8c\x9a'                                 # U+231A, a wide emoji by default
HEART=$'\xe2\x9d\xa4'                                 # U+2764, narrow unless followed by VS16
CAT=$'\xf0\x9f\x90\x88'                               # U+1F408, wide emoji
ROCKET=$'\xf0\x9f\x9a\x80'                            # U+1F680, wide emoji, one code point
FLAG=$'\xf0\x9f\x87\xba\xf0\x9f\x87\xb8'              # U+1F1FA U+1F1F8, a flag
CODER=$'\xf0\x9f\x91\xa9\xe2\x80\x8d\xf0\x9f\x92\xbb' # U+1F469 ZWJ U+1F4BB
GRIN=$'\xf0\x9f\x98\x80'                              # U+1F600, wide emoji
FILL=''
for _ in $(seq 1 32); do FILL="${FILL}."; done

usage() {
	cat <<'EOF'
Usage: text_sizing.sh [--no-pause] [--no-clear] [SECTION...]

Draws the text sizing (OSC 66) test pages one section at a time.

  --no-pause   do not wait for Enter between sections
  --no-clear   do not clear the screen between sections; the old screen is
               scrolled into the scrollback instead so absolute positions
               still work
  SECTION      run only the listed sections (1-10); default is all of them
  -h, --help   show this help

Sections:
   1  the protocol's own examples
   2  scales 1 to 7
   3  fractional scale alignment (v and h)
   4  explicit width w=1 to 7
   5  the four overwrite rules
   6  wrapping, DECAWM, blocks that do not fit, the bottom row
   7  editing controls (ICH DCH ECH EL ED IL DL scrolls DECDWL)
   8  the CPR support probe
   9  the cursor on a block
  10  copy and search

Use a window of at least 80 columns by 30 rows.
EOF
}

cleanup() {
	printf '\033[r\033[?7h\033[?25h\033[0 q\033[0m'
	if [ -n "$SAVED_STTY" ]; then
		stty "$SAVED_STTY" 2>/dev/null || true
	fi
}
trap cleanup EXIT

# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

# at ROW COL: move the cursor.
at() { printf '\033[%d;%dH' "$1" "$2"; }

# sgr PARAMS: set graphic rendition.
sgr() { printf '\033[%sm' "$1"; }

reset_sgr() { printf '\033[0m'; }

# osc66 METADATA TEXT: send one text sizing sequence terminated by BEL.
osc66() { printf '\033]66;%s;%s\007' "$1" "$2"; }

# at_text ROW COL TEXT: print plain text at a position.
at_text() {
	at "$1" "$2"
	printf '%s' "$3"
}

term_size() {
	local size
	if size=$(stty size 2>/dev/null) && [ -n "$size" ]; then
		ROWS=${size% *}
		COLS=${size#* }
	fi
}

# say COLOUR PREFIX TEXT: print a wrapped heading paragraph and count its lines.
say() {
	local out
	out=$(printf '%s%s' "$2" "$3" | fold -s -w "$((COLS - 2))")
	printf '\033[%sm%s\033[0m\n' "$1" "$out"
	HEAD_LINES=$((HEAD_LINES + $(printf '%s\n' "$out" | wc -l)))
}

expect() { say 0 'Expect: ' "$1"; }
differs() { say 33 'Differs from kitty: ' "$1"; }

# base_row: the first screen row below the heading.
base_row() { printf '%d' $((HEAD_LINES + 2)); }

# page_begin TITLE: start a fresh page.
page_begin() {
	term_size
	reset_sgr
	printf '\033[r\033[?7h'
	if [ "$CLEAR" = yes ]; then
		printf '\033[H\033[2J'
	else
		local i
		# CSI r above homes the cursor; line feeds from the bottom row
		# scroll the whole old page into the scrollback.
		at "$ROWS" 1
		for ((i = 0; i < ROWS; i++)); do printf '\n'; done
		printf '\033[H'
	fi
	printf '\033[1m%s\033[0m\n' "$1"
	HEAD_LINES=1
}

# pause [ROW COL]: wait for Enter. The prompt sits in the top right corner
# so it never covers a test. With ROW and COL the cursor is left there.
pause() {
	if [ "$PAUSE" != yes ]; then
		return 0
	fi
	printf '\0337'
	at 1 $((COLS - 19))
	printf '\033[7m Enter: continue \033[0m'
	if [ "$#" -ge 2 ]; then
		at "$1" "$2"
	else
		printf '\0338'
	fi
	local _line=''
	read -rs _line || true
	at 1 $((COLS - 19))
	printf '\033[K'
}

# ---------------------------------------------------------------------------
# Section 1: the protocol's own examples
# ---------------------------------------------------------------------------
section_1() {
	page_begin '1. The protocol examples'
	expect 'every line below is the example from the protocol text, in order. Double and triple sized text, half-height text with one cell per character, then the same half-height text with two characters per cell (Ha lf), then the width and fractional-scale examples. The last two lines are not from the protocol text: a flag and a ZWJ sequence (woman technologist) must each fill their block like the rocket beside them, neither shrunk nor shifted right. A heart with VS16 at s=2 stays a 2x2 block (VS16 widens only unscaled cells), so it is drawn half the size of the rocket, filling its own block.'
	differs 'the legacy body "66;dark" (no text field) draws nothing in freminal; nothing to compare here.'
	printf '\n'

	printf 's=2: '
	osc66 's=2' 'Double sized text'
	printf '\n\n'
	printf 's=3: '
	osc66 's=3' 'Triple sized text'
	printf '\n\n\n'
	printf 'n=1:d=2: '
	osc66 'n=1:d=2' 'Half sized text'
	printf '\n'
	printf 'n=1:d=2:w=1 (two characters per cell): '
	osc66 'n=1:d=2:w=1' 'Ha'
	osc66 'n=1:d=2:w=1' 'lf'
	printf '\n'
	printf 'w=0 split, s=2 "abc": '
	osc66 's=2' 'abc'
	printf '\n\n'
	printf 'cool-cat with w=1 per character, w=2 for the cat: '
	osc66 'w=1' 'c'
	osc66 'w=1' 'o'
	osc66 'w=1' 'o'
	osc66 'w=1' 'l'
	osc66 'w=1' '-'
	osc66 'w=2' "$CAT"
	printf '\n'
	printf 'same, w=0 for cool- then w=2 for the cat:           '
	osc66 '' 'cool-'
	osc66 'w=2' "$CAT"
	printf '\n'
	printf 'superscript pairs n=1:d=2:w=1: x'
	osc66 'n=1:d=2:w=1' 'ab'
	osc66 'n=1:d=2:w=1' 'cd'
	osc66 'n=1:d=2:w=1' 'ef'
	printf '\n'
	printf 'subscript pairs n=1:d=2:w=1:v=1: x'
	osc66 'n=1:d=2:w=1:v=1' 'ab'
	osc66 'n=1:d=2:w=1:v=1' 'cd'
	printf '\n'
	printf 'normal size, half a line above and below (s=2:n=1:d=2:v=2): '
	osc66 's=2:n=1:d=2:v=2' 'Centred'
	printf '\n\n'
	printf 'emoji sequences at s=2, each as large as the rocket: '
	osc66 's=2' "$ROCKET"
	osc66 's=2' "$FLAG"
	osc66 's=2' "$CODER"
	printf '\n\n'
	printf 'a heart with VS16 at s=2 is a 2x2 block, half the rocket (VS16 widens only unscaled cells): '
	osc66 's=2' "$HEART$VS16"
	printf '\n\n'
	printf 'the same in w=2 blocks, then text-style grin (VS15) in w=1: '
	osc66 'w=2' "$ROCKET"
	osc66 'w=2' "$FLAG"
	osc66 'w=2' "$CODER"
	osc66 'w=1' "$GRIN$VS15"
	printf '\n'
	pause
}

# ---------------------------------------------------------------------------
# Section 2: scales 1 to 7
# ---------------------------------------------------------------------------
section_2() {
	page_begin '2. Scales 1 to 7'
	expect 'the word "Hi" at s=1..7, side by side. Each block is s*2 columns wide and s rows tall, drawn at s times the base size; the blocks should be bottom-clean (no clipping, no overlap with the next one).'
	differs 'none.'
	local b s col
	b=$(base_row)
	# Each block is 2s columns wide; a 2-column gap keeps the 3-character
	# labels under neighbouring blocks apart.
	local cols=(2 6 12 20 30 42 56)
	for s in 1 2 3 4 5 6 7; do
		col=${cols[$((s - 1))]}
		at "$b" "$col"
		sgr '97;44'
		osc66 "s=$s" 'Hi'
		reset_sgr
		at_text $((b + 8)) "$col" "s=$s"
	done
	at_text $((b + 10)) 2 'Rendered size should grow with s; backgrounds (blue) show each block extent.'
	pause
}

# ---------------------------------------------------------------------------
# Section 3: fractional alignment
# ---------------------------------------------------------------------------
section_3() {
	page_begin '3. Fractional scale alignment'
	expect 'two frames of 2x2 cells (blue background). Inside each, the letter A is scaled by the fraction and placed by v (0 top, 1 bottom, 2 centred) and h (0 left, 1 right, 2 centred). Left frame n=1:d=2 (half size), right frame n=2:d=3 (two thirds). The cell counts never change.'
	differs 'v or h above 2 is clamped to 2 (centred) in freminal; kitty treats 3 as top / right. The last block on the page uses v=3:h=3.'
	local b f v h row col
	local fracs=('n=1:d=2' 'n=2:d=3')
	b=$(base_row)
	for f in 0 1; do
		at_text "$b" $((2 + f * 40)) "${fracs[$f]}  s=2:w=1"
		for v in 0 1 2; do
			for h in 0 1 2; do
				row=$((b + 1 + v * 4))
				col=$((2 + f * 40 + h * 12))
				at "$row" "$col"
				sgr '97;44'
				osc66 "s=2:w=1:${fracs[$f]}:v=$v:h=$h" 'A'
				reset_sgr
				at_text $((row + 2)) "$col" "v=$v h=$h"
			done
		done
	done
	at "$((b + 13))" 2
	sgr '97;44'
	osc66 's=2:w=1:n=1:d=2:v=3:h=3' 'A'
	reset_sgr
	at_text $((b + 13)) 6 'v=3 h=3 (out of range)'
	pause
}

# ---------------------------------------------------------------------------
# Section 4: explicit width
# ---------------------------------------------------------------------------
section_4() {
	page_begin '4. Explicit width w=1..7'
	expect 'left column s=1, right column s=2. For each w a blue block with "Hi" (fits, drawn at natural size in w cells) and a green block with a ten-letter word (too wide; it is shrunk uniformly so every letter stays visible). The block is s*w cells wide.'
	differs 'text wider than its w cells is shrunk to fit in freminal; kitty draws it at full size and clips the overflow. At the bottom, a 30-letter text in w=2 shows all 30 letters shrunk in freminal; kitty keeps only the first 24 code points of any w!=0 text.'
	local b s w row col
	b=$(base_row)
	for s in 1 2; do
		col=$((2 + (s - 1) * 40))
		at_text "$b" "$col" "s=$s"
		for w in 1 2 3 4 5 6 7; do
			row=$((b + 1 + (w - 1) * s))
			at "$row" "$col"
			sgr '97;44'
			osc66 "s=$s:w=$w" 'Hi'
			sgr '30;42'
			osc66 "s=$s:w=$w" 'ABCDEFGHIJ'
			reset_sgr
			printf ' w=%d' "$w"
		done
	done
	row=$((b + 17))
	at_text "$row" 2 '30 letters, w=2, s=1 and s=2:'
	at $((row + 1)) 2
	sgr '30;43'
	osc66 's=1:w=2' 'abcdefghijklmnopqrstuvwxyz0123'
	reset_sgr
	at $((row + 1)) 12
	sgr '30;43'
	osc66 's=2:w=2' 'abcdefghijklmnopqrstuvwxyz0123'
	reset_sgr
	pause
}

# ---------------------------------------------------------------------------
# Section 5: overwrite rules
# ---------------------------------------------------------------------------

# case_pos INDEX: set CASE_ROW and CASE_COL for the INDEXth case on the page.
case_pos() {
	CASE_ROW=$(($(base_row) + ($1 / 4) * 7))
	CASE_COL=$((2 + ($1 % 4) * 19))
}

section_5() {
	page_begin '5. Overwrite rules'
	expect 'rule 1 (top row): an accent joins the A; VS15 halves the natural-width watch block to 2x2 (right half blank); VS16 does not widen the scaled heart block (plain heart+VS16 beside it does widen); VS15 does not shrink a w=2 block. Rule 2: writing Z on the top-left cell removes the whole block. Rule 3: Z on another top-row cell of a 3x3 block replaces the whole block with blanks. Rule 4: ZZ written on a lower row of a 2x2 block lands to the right of the block, whether DECAWM is on or off.'
	differs 'none known.'
	# Row 1 of cases: rule 1 variants.
	case_pos 0
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2:w=1' 'A'
	printf '%s' "$COMBINING_ACUTE"
	reset_sgr
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 1 accent'

	case_pos 1
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2' "$WATCH"
	printf '%s' "$VS15"
	reset_sgr
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 1 VS15 halves'

	case_pos 2
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2' "$HEART"
	printf '%s' "$VS16"
	reset_sgr
	printf ' '
	printf '%s%s' "$HEART" "$VS16"
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'VS16 no widen'

	case_pos 3
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2:w=2' "$WATCH"
	printf '%s' "$VS15"
	reset_sgr
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'VS15 with w=2'

	# Row 2 of cases: rules 2 to 4.
	case_pos 4
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2:w=1' 'A'
	reset_sgr
	at "$CASE_ROW" "$CASE_COL"
	printf 'Z'
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 2 top-left'

	case_pos 5
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=3:w=1' 'A'
	reset_sgr
	at "$CASE_ROW" $((CASE_COL + 1))
	printf 'Z'
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 3 top row'

	case_pos 6
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2:w=1' 'A'
	reset_sgr
	at $((CASE_ROW + 1)) "$CASE_COL"
	printf 'ZZ'
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 4 DECAWM on'

	case_pos 7
	at "$CASE_ROW" "$CASE_COL"
	sgr '97;44'
	osc66 's=2:w=1' 'A'
	reset_sgr
	printf '\033[?7l'
	at $((CASE_ROW + 1)) "$CASE_COL"
	printf 'ZZ'
	printf '\033[?7h'
	at_text $((CASE_ROW + 4)) "$CASE_COL" 'rule 4 DECAWM off'

	pause
}

# ---------------------------------------------------------------------------
# Section 6: wrapping
# ---------------------------------------------------------------------------
section_6() {
	page_begin '6a. Wrapping and blocks that do not fit'
	expect 'a) DECAWM on: a 4-wide block started two cells from the right edge moves to the start of the next line. b) DECAWM off: the block backs up and ends flush with the right edge. c) inside a 3-row scroll region an s=4 block is discarded (nothing drawn, cursor unchanged) while an s=3 block (green) is drawn.'
	differs 'none; both follow kitty. To see the whole-screen discard, shrink the window below 49 columns (or below 7 rows) and send "s=7:w=7" by hand. Afterwards try resizing the window narrower and wider: freminal keeps a block only if all its rows keep it in the same columns, otherwise erases it; kitty relocates whole blocks.'
	local b
	b=$(base_row)
	at_text "$b" 1 'a) DECAWM on, s=2:w=2 started 2 cells from the right edge:'
	at $((b + 1)) $((COLS - 1))
	sgr '97;44'
	osc66 's=2:w=2' 'AB'
	reset_sgr

	at_text $((b + 5)) 1 'b) DECAWM off, same block:'
	printf '\033[?7l'
	at $((b + 6)) $((COLS - 1))
	sgr '97;44'
	osc66 's=2:w=2' 'AB'
	reset_sgr
	printf '\033[?7h'

	at_text $((b + 9)) 1 'c) 3-row scroll region: s=4 discarded (left), s=3 drawn (right):'
	printf '\033[%d;%dr' $((b + 10)) $((b + 12))
	at $((b + 10)) 2
	sgr '97;41'
	osc66 's=4:w=1' 'D'
	at $((b + 10)) 20
	sgr '30;42'
	osc66 's=3:w=1' 'K'
	reset_sgr
	printf '\033[r'
	# CSI r homes the cursor; leave it below the page instead.
	pause $((b + 14)) 1

	page_begin '6b. A block at the bottom row'
	expect 'five numbered lines at the bottom, then an s=3 block written on the last row. The screen scrolls up two lines, the block is drawn on the last three rows with its top row where the cursor was moved to, and nothing is discarded.'
	differs 'none; follows kitty.'
	local r
	for r in 1 2 3 4 5; do
		at_text $((ROWS - 5 + r)) 1 "bottom line $r"
	done
	at "$ROWS" 20
	sgr '97;44'
	osc66 's=3:w=1' 'Q'
	reset_sgr
	pause
}

# ---------------------------------------------------------------------------
# Section 7: editing controls
# ---------------------------------------------------------------------------

# scene ROW COL: a four-row test card with several blocks. Block positions
# are relative to COL: A (s=2) at 4, B (s=3) at 10, C (s=2:w=2) at 18, two
# single-row blocks E at row 3 col 14 and row 4 col 8, F at row 4 col 28.
scene() {
	local row=$1 col=$2 i
	for i in 1 2 3 4; do
		at_text $((row + i)) "$col" "$FILL"
	done
	at $((row + 1)) $((col + 4))
	sgr '97;44'
	osc66 's=2:w=1' 'A'
	at $((row + 1)) $((col + 10))
	sgr '97;42'
	osc66 's=3:w=1' 'B'
	at $((row + 2)) $((col + 18))
	sgr '97;45'
	osc66 's=2:w=2' 'CC'
	at $((row + 3)) $((col + 14))
	sgr '30;43'
	osc66 's=1:w=2' 'E'
	at $((row + 4)) $((col + 8))
	osc66 's=1:w=2' 'E'
	at $((row + 4)) $((col + 28))
	sgr '30;46'
	osc66 's=1:w=2' 'F'
	reset_sgr
}

# scene_g ROW COL: an extra s=2 block G on rows 3 and 4 of a scene.
scene_g() {
	at $(($1 + 3)) $(($2 + 24))
	sgr '97;41'
	osc66 's=2:w=1' 'G'
	reset_sgr
}

# scene_case ROW LABEL REL_ROW REL_COL SEQUENCE: draw a scene at column 2,
# label it, then place the cursor and send one editing sequence.
scene_case() {
	scene "$1" 2
	at_text "$1" 2 "$2"
	at $(($1 + $3)) $((2 + $4))
	printf '%s' "$5"
}

section_7() {
	local b
	page_begin '7a. ICH, DCH, ECH'
	expect 'each card has blocks A (2x2), B (3x3), C (2x2, wide), single-row blocks E and F, in dotted rows. ICH 2 and DCH 2 at the cursor just right of B: C and the E right of B are erased, A and B stay. ECH 2 on B: B is erased, the rest stays.'
	differs 'none.'
	b=$(base_row)
	scene_case "$b" 'ICH 2 right of B (row 3)' 3 13 $'\033[2@'
	scene_case $((b + 6)) 'DCH 2 right of B (row 3)' 3 13 $'\033[2P'
	scene_case $((b + 12)) 'ECH 2 on B (row 2)' 2 11 $'\033[2X'
	pause

	page_begin '7b. EL 0, 1, 2'
	expect 'cursor on B in row 2. EL 0 (to end of line): B and C erased, A stays. EL 1 (to cursor): A and B erased, C stays. EL 2 (whole line): A, B and C all erased.'
	differs 'none.'
	b=$(base_row)
	scene_case "$b" 'EL 0' 2 11 $'\033[0K'
	scene_case $((b + 6)) 'EL 1' 2 11 $'\033[1K'
	scene_case $((b + 12)) 'EL 2' 2 11 $'\033[2K'
	pause

	local mode
	for mode in 0 1 2; do
		page_begin "7c. ED $mode"
		case $mode in
		0) expect 'cursor on B in row 2, ED 0 (cursor to end of screen): B and C erased, A stays; the rest of the screen below is cleared.' ;;
		1) expect 'cursor on B in row 2, ED 1 (start of screen to cursor): the screen above and A and B are erased, C stays.' ;;
		*) expect 'ED 2 (whole screen): everything is erased, including every block.' ;;
		esac
		differs 'none.'
		b=$(base_row)
		scene "$b" 2
		at $((b + 2)) 13
		printf '\033[%dJ' "$mode"
		at_text $((ROWS - 2)) 1 "ED $mode done. Blocks that touched the erased region must be gone."
		pause
	done

	page_begin '7d. IL'
	expect 'cursor in row 2, IL 1. A and B (split by the insertion line) are erased; C (starting on that line) moves down intact; the single-row blocks move down. The red Z block at the bottom edge is pushed off and must be erased.'
	differs 'when IL (or SD or RI) pushes rows of a block off the bottom edge, freminal erases the whole block at once; kitty leaves it drawn, clipped, until the next line scrolls in.'
	b=$(base_row)
	scene "$b" 2
	at_text "$b" 2 'IL 1 at row 2'
	at $((ROWS - 1)) 2
	sgr '97;41'
	osc66 's=2:w=1' 'Z'
	reset_sgr
	at $((b + 2)) 1
	printf '\033[1L'
	at_text $((ROWS - 4)) 1 'Red Z block should be gone (pushed off the bottom).'
	pause

	page_begin '7e. DL'
	expect 'cursor in row 2, DL 1: every block touching the deleted row (A, B and C) is erased; the single-row blocks below move up.'
	differs 'none.'
	b=$(base_row)
	scene "$b" 2
	at_text "$b" 2 'DL 1 at row 2'
	at $((b + 2)) 1
	printf '\033[1M'
	pause

	page_begin '7f. Scroll within a region'
	expect 'both cards have a 3-row scroll region on rows 2 to 4. Top card SU 1: A and B (crossing the region top) and C (its top row is scrolled out) are erased, G moves up one row intact. Bottom card SD 1: A and B erased, C moves down intact, G (pushed past the region bottom) is erased.'
	differs 'SD pushing G past the region bottom: freminal erases the whole block at once; kitty leaves it drawn, clipped, until the next line scrolls in (as in 7d).'
	b=$(base_row)
	scene "$b" 2
	scene_g "$b" 2
	at_text "$b" 2 'SU 1, region rows 2-4'
	scene $((b + 7)) 2
	scene_g $((b + 7)) 2
	at_text $((b + 7)) 2 'SD 1, region rows 2-4'
	printf '\033[%d;%dr' $((b + 2)) $((b + 4))
	printf '\033[1S'
	printf '\033[r'
	printf '\033[%d;%dr' $((b + 9)) $((b + 11))
	printf '\033[1T'
	printf '\033[r'
	# CSI r homes the cursor; leave it below the cards instead.
	pause $((b + 13)) 1

	page_begin '7g. Full-screen scroll'
	expect 'SU 2 on the whole screen: the card moves up intact. Then more lines are scrolled so the top rows of A and B leave the screen. The part still visible should look right and, if you scroll back through history, the whole blocks reappear.'
	differs 'none; follows kitty.'
	b=$(base_row)
	scene "$b" 2
	at_text "$b" 2 'full-screen SU'
	printf '\033[2S'
	pause
	printf '\033[%dS' $((b - 1))
	at_text "$ROWS" 1 'scrolled; use the scrollback to see the whole blocks'
	pause

	page_begin '7h. DECDWL on rows with blocks'
	expect 'DECDWL on card row 1 (holding A and B, both taller than one row) erases those blocks. DECDWL on row 4 (single-row blocks E and F) keeps them as wide characters, doubled on screen. On the last line DECDWL is set, then an s=2 sequence (ignored, nothing drawn) and a w=2 s=1 block (drawn double width).'
	differs 'kitty has no DECDWL, so there is nothing to compare; this checks freminal only.'
	b=$(base_row)
	scene "$b" 2
	at $((b + 1)) 1
	printf '\033#6'
	at $((b + 4)) 1
	printf '\033#6'
	at $((b + 6)) 1
	printf '\033#6'
	osc66 's=2' 'X'
	sgr '97;44'
	osc66 's=1:w=2' 'YZ'
	reset_sgr
	pause
	at $((b + 1)) 1
	printf '\033#5'
	at $((b + 4)) 1
	printf '\033#5'
	at $((b + 6)) 1
	printf '\033#5'
}

# ---------------------------------------------------------------------------
# Section 8: the CPR probe
# ---------------------------------------------------------------------------

# read_cpr: read one cursor position report from the tty and print its column.
read_cpr() {
	local reply=''
	local delim=R
	IFS= read -r -s -t 2 -d "$delim" reply || true
	reply=${reply#*\[}
	printf '%s' "${reply#*;}"
}

section_8() {
	page_begin '8. CPR support probe'
	expect 'the three reported columns: baseline, then baseline+2 after w=2 (width supported), then baseline+4 after s=2 (scale supported). A terminal without the protocol reports the same column three times.'
	differs 'none.'
	local b c0 c1 c2
	b=$(base_row)
	if [ ! -t 0 ]; then
		printf 'stdin is not a terminal; skipping the probe.\n'
		pause
		return 0
	fi
	at "$((b + 1))" 1
	SAVED_STTY=$(stty -g)
	stty -icanon -echo
	printf '\r\033[6n'
	c0=$(read_cpr)
	osc66 'w=2' ' '
	printf '\033[6n'
	c1=$(read_cpr)
	osc66 's=2' ' '
	printf '\033[6n'
	c2=$(read_cpr)
	stty "$SAVED_STTY"
	SAVED_STTY=''
	at "$((b + 4))" 1
	printf 'reported columns: baseline=%s after w=2: %s after s=2: %s\n' "${c0:-none}" "${c1:-none}" "${c2:-none}"
	if [ -n "$c0" ] && [ -n "$c1" ] && [ -n "$c2" ]; then
		printf 'width moved the cursor by %d, scale by %d\n' $((c1 - c0)) $((c2 - c1))
	else
		printf 'no reply to at least one query (timed out after 2 seconds)\n'
	fi
	pause
}

# ---------------------------------------------------------------------------
# Section 9: cursor on a block
# ---------------------------------------------------------------------------
section_9() {
	page_begin '9. Cursor on a block'
	expect 'a 3x3 block with the cursor sitting on one of its cells. A block cursor covers all nine cells, an underline cursor runs under the bottom row across the full width, a bar cursor covers the first column of every row. Repeat at the top-left and bottom-right cells; the large cursor should appear on every cell. Click another window to see the hollow (unfocused) cursor: an outline around the whole block.'
	differs 'freminal draws the large cursor on any cell of the block; kitty draws it only when the cursor is on the top-left cell. An unfocused hollow cursor outlines the whole block in freminal and one cell in kitty.'
	local b shape name
	b=$(base_row)
	at "$((b + 1))" 10
	sgr '97;44'
	osc66 's=3:w=1' 'M'
	reset_sgr
	printf '\033[?25h'
	for shape in 2 4 6; do
		case $shape in
		2) name='steady block' ;;
		4) name='steady underline' ;;
		*) name='steady bar' ;;
		esac
		printf '\033[%d q' "$shape"
		at "$((b + 5))" 2
		printf '\033[2Kcursor shape: %s, on the middle cell' "$name"
		pause "$((b + 2))" 11
	done
	printf '\033[2 q'
	at "$((b + 5))" 2
	printf '\033[2Kblock cursor on the top-left cell'
	pause "$((b + 1))" 10
	at "$((b + 5))" 2
	printf '\033[2Kblock cursor on the bottom-right cell'
	pause "$((b + 3))" 12
	printf '\033[0 q'
}

# ---------------------------------------------------------------------------
# Section 10: copy and search
# ---------------------------------------------------------------------------
section_10() {
	page_begin '10. Copy and search'
	expect 'a 14x2 block reading "Copy me" between two lines of ordinary text. Select from the start of the line above to the end of the line below with the mouse and paste elsewhere: the block text is copied once, in place, ("Copy me" once). A selection that touches any cell of the block, on either row, highlights the whole 14x2 block and copies "Copy me" once; try one that starts on the lower row. Search for "Copy me" in the terminal search: it should be found.'
	differs 'none known.'
	local b
	b=$(base_row)
	at_text "$b" 1 'line above the block'
	at_text $((b + 1)) 1 'before <'
	osc66 's=2:w=7' 'Copy me'
	printf '> after'
	at_text $((b + 3)) 1 'line below the block'
	at_text $((b + 5)) 1 'Try a rectangular selection too.'
	pause
}

# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------
while [ "$#" -gt 0 ]; do
	case $1 in
	--no-pause) PAUSE=no ;;
	--no-clear) CLEAR=no ;;
	-h | --help)
		usage
		exit 0
		;;
	[1-9] | 10) SECTIONS+=("$1") ;;
	*)
		printf 'unknown argument: %s\n' "$1" >&2
		usage >&2
		exit 2
		;;
	esac
	shift
done

if [ ! -t 0 ]; then
	PAUSE=no
fi

if [ "${#SECTIONS[@]}" -eq 0 ]; then
	SECTIONS=(1 2 3 4 5 6 7 8 9 10)
fi

for n in "${SECTIONS[@]}"; do
	"section_$n"
done

printf '\033[%d;1H\n' "$ROWS"
