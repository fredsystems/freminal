#!/usr/bin/env bash
#
# Compare the Unicode version freminal's width tables are pinned to against
#   * the Unicode version kitty's text-sizing spec says its algorithm is based
#     on, and
#   * the latest published Unicode version,
# and open a GitHub issue for each that differs.
#
# Applications that follow kitty's text-sizing algorithm compute cell widths
# from kitty's Unicode version, so freminal must agree with it. Being ahead of
# kitty is as wrong as being behind: the cursor desynchronises either way. The
# latest-Unicode check is an early warning that kitty will move.
#
# The pinned version is read from the generated table, not repeated here.
#
# Comparison:
#   * kitty's page states a bare major ("version 17"), and may in future state
#     "17.1" or "17.0.0". The kitty version is compared against as many
#     components as the page gives: "17" matches any pinned 17.x.y, "17.1"
#     matches only 17.1.y.
#   * The latest Unicode version is read from the UCD ReadMe as a full
#     major.minor.patch and must equal the pinned triple.
#
# A fetch or parse failure exits non-zero BEFORE any issue is touched, so a
# broken scraper fails the job visibly rather than looking like "no drift".
#
# Environment:
#   GH_TOKEN         token for `gh` (the workflow passes GITHUB_TOKEN)
#   DRY_RUN=1        print the issues that would be created instead of calling `gh`
#   KITTY_SPEC_URL   override the kitty spec URL (testing)
#   UCD_README_URL   override the UCD ReadMe URL (testing)

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

readonly TABLES_FILE="freminal-common/src/buffer_states/unicode_cells/tables.rs"
readonly KITTY_SPEC_URL="${KITTY_SPEC_URL:-https://sw.kovidgoyal.net/kitty/text-sizing-protocol/}"
readonly UCD_README_URL="${UCD_README_URL:-https://www.unicode.org/Public/UCD/latest/ReadMe.txt}"
readonly LABEL="unicode-version"

die() {
	echo "::error::$*" >&2
	exit 1
}

fetch() {
	curl --fail --silent --show-error --location --retry 3 --max-time 60 "$1" ||
		die "failed to fetch $1"
}

# --- pinned version ----------------------------------------------------------

pinned_re='pub const UNICODE_VERSION: \(u8, u8, u8\) = \(([0-9]+), ([0-9]+), ([0-9]+)\);'
pinned_line="$(grep -E "${pinned_re}" "${TABLES_FILE}" || true)"
[[ "${pinned_line}" =~ ${pinned_re} ]] ||
	die "could not parse UNICODE_VERSION from ${TABLES_FILE}"
pinned_major="${BASH_REMATCH[1]}"
pinned_minor="${BASH_REMATCH[2]}"
pinned_patch="${BASH_REMATCH[3]}"
pinned="${pinned_major}.${pinned_minor}.${pinned_patch}"

# --- kitty spec --------------------------------------------------------------

# The sentence reads "...the algorithm is based on Unicode version 17." and is
# wrapped across lines in the source; strip tags and collapse whitespace first.
kitty_page="$(fetch "${KITTY_SPEC_URL}")"
kitty_text="$(printf '%s' "${kitty_page}" | sed 's/<[^>]*>/ /g' | tr -s '[:space:]' ' ')"
kitty_re='based on Unicode version ([0-9]+(\.[0-9]+){0,2})'
[[ "${kitty_text}" =~ ${kitty_re} ]] ||
	die "could not find \"based on Unicode version N\" in ${KITTY_SPEC_URL}"
kitty="${BASH_REMATCH[1]}"

# --- latest Unicode ----------------------------------------------------------

ucd_text="$(fetch "${UCD_README_URL}" | tr -s '[:space:]' ' ')"
ucd_re='version ([0-9]+\.[0-9]+\.[0-9]+) of the Unicode Character Database'
[[ "${ucd_text}" =~ ${ucd_re} ]] ||
	die "could not find \"version N.N.N of the Unicode Character Database\" in ${UCD_README_URL}"
latest="${BASH_REMATCH[1]}"

echo "pinned (tables.rs): ${pinned}"
echo "kitty text-sizing spec: ${kitty}"
echo "latest Unicode (UCD): ${latest}"

# --- compare -----------------------------------------------------------------

# True when the pinned version starts with every component of $1.
prefix_matches_pinned() {
	[[ "${pinned}." == "$1."* ]]
}

titles=()
bodies=()

if ! prefix_matches_pinned "${kitty}"; then
	titles+=("Unicode version watch: kitty text-sizing spec is based on Unicode ${kitty} (freminal pins ${pinned})")
	bodies+=("The kitty text-sizing protocol page (${KITTY_SPEC_URL}) says its algorithm is based on Unicode version ${kitty}. freminal's width tables are pinned to Unicode ${pinned}.

Applications that follow kitty's algorithm compute widths from kitty's Unicode version, so freminal must match it: if freminal's idea of a width differs from the application's, the cursor desynchronises. Being ahead is as wrong as being behind.

Follow the upgrade procedure in the \`freminal-unicode-tables\` skill (\`.opencode/skills/freminal-unicode-tables/SKILL.md\`), including re-reading kitty's spec text for rule changes.")
fi

if [[ "${latest}" != "${pinned}" ]]; then
	titles+=("Unicode version watch: Unicode ${latest} is released (freminal pins ${pinned})")
	bodies+=("The latest published Unicode version is ${latest} (${UCD_README_URL}). freminal's width tables are pinned to Unicode ${pinned}.

Do not upgrade ahead of kitty: freminal tracks the version kitty's text-sizing spec is based on. This issue is an early warning that kitty may move. When the kitty spec page moves to this version, follow the upgrade procedure in the \`freminal-unicode-tables\` skill (\`.opencode/skills/freminal-unicode-tables/SKILL.md\`).")
fi

if [[ ${#titles[@]} -eq 0 ]]; then
	echo "no drift: tables, kitty spec and latest Unicode agree on ${pinned}"
	exit 0
fi

# --- report ------------------------------------------------------------------

if [[ "${DRY_RUN:-0}" == "1" ]]; then
	for i in "${!titles[@]}"; do
		echo "DRY RUN: would ensure label '${LABEL}' and open issue:"
		echo "  title: ${titles[$i]}"
		echo "  body:"
		printf '%s\n' "${bodies[$i]}" | sed 's/^/    /'
	done
	exit 0
fi

gh label create "${LABEL}" --force \
	--color "5319e7" \
	--description "Unicode version drift between freminal's tables, kitty's spec and the latest Unicode"

for i in "${!titles[@]}"; do
	title="${titles[$i]}"
	# Match on the exact title in any state, so an issue the maintainer closed
	# (deliberately holding) is not re-opened every week. The title carries both
	# versions, so a further change of either produces a new title and a new issue.
	existing="$(
		gh issue list --state all --label "${LABEL}" \
			--search "in:title \"${title}\"" --json number,title |
			jq -r --arg title "${title}" \
				'[.[] | select(.title == $title)] | first | .number // empty'
	)"
	if [[ -n "${existing}" ]]; then
		echo "issue #${existing} already tracks: ${title}"
		continue
	fi
	gh issue create --title "${title}" --label "${LABEL}" --body "${bodies[$i]}"
done
