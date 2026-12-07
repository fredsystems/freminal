# shellcheck shell=bash
# Pinned peer terminals and workload tools for the terminal parity runner.
#
# Sourced by run-matrix.sh; never executed. Every path below is the out path
# of one nixpkgs attribute at the single nixpkgs revision this repository's
# flake.lock locks (x86_64-linux), so a measurement names exactly what ran.
#
# Store paths are garbage-collected, so a pin can be absent on a host. The
# runner fails before any window spawns when a path it needs is missing; realise
# it with the command `parity_pin_build_command ATTR` prints, which builds the
# same revision and so produces the identical out path.
#
# To move the pins: take the new `nixpkgs` rev from flake.lock, then for each
# attribute run
#   nix eval --raw --inputs-from . nixpkgs#ATTR.outPath
# and update the matching variable here.

readonly PARITY_NIXPKGS_REV="c555305170f8bdcc9d420912c04cdf3d6d61d08c"

# nixpkgs attribute names, so a script can build or inspect a pin.
readonly PARITY_WEZTERM_ATTR="wezterm"
readonly PARITY_GHOSTTY_ATTR="ghostty"
readonly PARITY_BTOP_ATTR="btop"
readonly PARITY_HTOP_ATTR="htop"
# `watch` ships in procps.
readonly PARITY_WATCH_ATTR="procps"

# Pinned out paths for those attributes at PARITY_NIXPKGS_REV.
readonly PARITY_WEZTERM_OUT="/nix/store/lcxw8pnlvgqxcnb8l4vf4cmnk8msbd3n-wezterm-0-unstable-2026-11-20"
readonly PARITY_GHOSTTY_OUT="/nix/store/y0gjazzxvy1fdr8kyq104q07j12fyfyn-ghostty-1.4.0"
readonly PARITY_BTOP_OUT="/nix/store/1r7v9ccgc6bkksxz3svx3s8rdhlnygbs-btop-1.4.8"
readonly PARITY_HTOP_OUT="/nix/store/xgzzzwzrp1s60gfmcs6v8ayyhpc48gcy-htop-3.5.3"
readonly PARITY_WATCH_OUT="/nix/store/bb97k9p6d38i2c34c2v44ds3ma0j6f94-procps-4.0.7"

# The command that realises the pin for an attribute.
parity_pin_build_command() {
	printf 'nix build github:NixOS/nixpkgs/%s#%s\n' "${PARITY_NIXPKGS_REV}" "$1"
}

# One `ATTR OUT_PATH` line per pin. A later script can build each attribute at
# the pinned revision and assert the resulting out path equals this table.
parity_pin_table() {
	printf '%s %s\n' \
		"${PARITY_WEZTERM_ATTR}" "${PARITY_WEZTERM_OUT}" \
		"${PARITY_GHOSTTY_ATTR}" "${PARITY_GHOSTTY_OUT}" \
		"${PARITY_BTOP_ATTR}" "${PARITY_BTOP_OUT}" \
		"${PARITY_HTOP_ATTR}" "${PARITY_HTOP_OUT}" \
		"${PARITY_WATCH_ATTR}" "${PARITY_WATCH_OUT}"
}
