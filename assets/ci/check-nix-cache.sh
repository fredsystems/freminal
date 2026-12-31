#!/usr/bin/env bash
# Check, without credentials, that a binary cache really serves the given store
# paths, so that a push which did nothing fails.
#
# Usage: check-nix-cache.sh CACHE_URL PUBLIC_KEY ROOT...
#
# PUBLIC_KEY is the full key, NAME:BASE64.
#
# Each ROOT must be served by CACHE_URL itself, signed with PUBLIC_KEY. The rest
# of each ROOT's closure may instead come from cache.nixos.org, which a push
# does not copy from.
#
# Whatever CACHE_URL serves is downloaded and verified against its recorded hash
# and signature, since a narinfo alone does not show that the archive is there
# or good. Paths served only by cache.nixos.org are checked by narinfo alone.
#
# ATTEMPTS (default 6) and DELAY (seconds, default 10) control retries: a CDN
# can keep serving an old "not found" for a short while.
#
# Runs under macOS's bash 3.2 as well: no mapfile, no associative arrays.
set -euo pipefail

if [ "$#" -lt 3 ]; then
	echo "usage: $0 CACHE_URL PUBLIC_KEY ROOT..." >&2
	exit 2
fi

cache_url="${1%/}"
public_key="$2"
shift 2

case "$public_key" in
?*:?*) ;;
*)
	echo "not a public key of the form NAME:BASE64: $public_key" >&2
	exit 2
	;;
esac
key_name="${public_key%%:*}"

for root in "$@"; do
	case "$root" in
	/nix/store/?*) ;;
	*)
		echo "not a store path: $root" >&2
		exit 2
		;;
	esac
done

attempts="${ATTEMPTS:-6}"
delay="${DELAY:-10}"
upstream_url="https://cache.nixos.org"
upstream_key="cache.nixos.org-1"
newline=$'\n'

last_error=""
checked=0
from_cache=0
missing=0

# served URL KEY PATH: succeeds if URL has a narinfo for exactly PATH that is
# signed with KEY. Otherwise sets last_error.
served() {
	local url="$1" key="$2" path="$3" base info

	base="${path##*/}"
	# -q must come first: it stops curl reading any curlrc.
	if ! info="$(curl -q -fsS --connect-timeout 10 --max-time 30 "$url/${base:0:32}.narinfo" 2>&1)"; then
		last_error="$info"
		return 1
	fi

	info="$newline$info$newline"
	case "$info" in
	*"${newline}StorePath: $path$newline"*) ;;
	*)
		last_error="$url answered for a different store path"
		return 1
		;;
	esac
	case "$info" in
	*"${newline}Sig: $key:"*) ;;
	*)
		last_error="$url has no signature from $key"
		return 1
		;;
	esac
}

# verified PATH: succeeds if the archive CACHE_URL serves for PATH matches its
# recorded hash and is signed with PUBLIC_KEY. Otherwise sets last_error. A
# cached "not found" is ignored, so that a retry asks the cache again.
verified() {
	local output

	if ! output="$(nix store verify --store "$cache_url" \
		--option trusted-public-keys "$public_key" \
		--option narinfo-cache-negative-ttl 0 \
		"$1" 2>&1)"; then
		last_error="$output"
		return 1
	fi
}

# check PATH UPSTREAM: UPSTREAM is "allow" if cache.nixos.org may serve PATH.
check() {
	local path="$1" upstream="$2" attempt=1

	checked=$((checked + 1))
	while :; do
		if served "$cache_url" "$key_name" "$path"; then
			if verified "$path"; then
				from_cache=$((from_cache + 1))
				return 0
			fi
		elif [ "$upstream" = allow ] && served "$upstream_url" "$upstream_key" "$path"; then
			return 0
		fi
		if [ "$attempt" -ge "$attempts" ]; then
			break
		fi
		attempt=$((attempt + 1))
		sleep "$delay"
	done

	echo "::error::not served by $cache_url: $path"
	echo "$last_error"
	missing=$((missing + 1))
}

# The roots come first, so that they are reported even if the closure cannot be
# listed.
for root in "$@"; do
	check "$root" deny
done

# Assigned on its own so that a failure of nix is not hidden.
if ! closure="$(nix path-info -r "$@")"; then
	echo "::error::nix path-info could not list the closure of: $*"
	exit 1
fi
if [ -z "$closure" ]; then
	echo "::error::nix path-info listed no paths for: $*"
	exit 1
fi

while IFS= read -r path; do
	is_root=no
	for root in "$@"; do
		if [ "$path" = "$root" ]; then
			is_root=yes
		fi
	done
	if [ "$is_root" = no ]; then
		check "$path" allow
	fi
done <<<"$closure"

if [ "$missing" -gt 0 ]; then
	echo "::error::$missing of $checked store paths are missing"
	exit 1
fi

echo "All $checked store paths are served; $from_cache of them by $cache_url."
