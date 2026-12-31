#!/usr/bin/env bash
# Times how long a pane stands still when its program ends during a flood of
# output that is slow to apply. Headless: no window, no desktop input.
#
#   run.sh <directory holding before-bin and after-bin>
#
# Each binary is the freminal library's release test executable with the probe
# added. probe-before.diff applies to 91ddb587 and probe-after.diff to
# 23758d12 (git apply --unidiff-zero). For example:
#   cargo test --release -p freminal --lib --no-run
#
# results.txt is the output of this script, which then had the directory
# written in instead of taking it as an argument. Nothing else differs but
# quoting.
#
# The builds are interleaved, and the one that goes first changes each pass.
D=${1:?directory holding before-bin and after-bin}
psi() { awk '/^some/{sub("avg10=","",$2);print $2}' /proc/pressure/cpu; }
tot() { awk '/^some/{sub("total=","",$5);print $5}' /proc/pressure/cpu; }
quiet() {
	for _ in $(seq 24); do
		p=$(psi)
		awk "BEGIN{exit !($p<2)}" && return
		sleep 5
	done
	echo "NOT QUIET psi=$p"
}
one() { # binary label test
	quiet
	l0=$(cut -d' ' -f1 /proc/loadavg) t0=$(tot) s=$(date +%s%N)
	out=$(timeout 280 "$D/$1-bin" --ignored --nocapture "$3" 2>&1)
	rc=$?
	e=$(date +%s%N) t1=$(tot)
	stall=$(awk "BEGIN{printf \"%.2f\", ($t1-$t0)/(($e-$s)/1000)*100}")
	echo "$(date +%T) $1 $2 rc=$rc load=$l0->$(cut -d' ' -f1 /proc/loadavg) stall%=$stall | $(grep -oE 'EXIT.*|CONSENT.*|flood_wall_ms=.*|panicked.*' <<<"$out" | tr '\n' ';')"
}
order() { if (($1 % 2)); then echo before after; else echo after before; fi; }
echo "start $(uptime)"
sha256sum "$D/before-bin" "$D/after-bin"
for i in 1 2 3; do
	for w in lfwide:300x120:3000000:close:raw lfhalf:300x120:1500000:hold:raw lfhalf:300x120:750000:hold:cooked blockhalf:300x120:1500000:hold:raw seq:200x50:20000000:close:cooked; do
		for n in $(order "$i"); do WORK=$w one "$n" "pass$i" probe_exit; done
	done
done
for i in 1 2 3; do
	for n in $(order "$i"); do WORK=lfhalf:300x120:1500000:hold:raw DROP=1 one "$n" "closed$i" probe_exit; done
	for n in $(order "$i"); do one "$n" "consent$i" probe_consent; done
done
for i in $(seq 10); do for t in flood_seq flood_zeros; do for n in $(order "$i"); do one "$n" "$t" "$t"; done; done; done
echo "end $(uptime)"
