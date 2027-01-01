#!/usr/bin/env bash
# The strict performance suite: how punctual the program is, and what it costs.
#
#     scripts/validate-performance.sh            # refuses a host that is not fit for it
#     scripts/validate-performance.sh --anyway   # runs all the same; nothing it says qualifies
#
# A controlled host has at least four processors, so that the servers of the fakes do not take
# the client's, and does nothing else meanwhile. On any other host a correct program misses
# these limits whenever something else was given the processor at the wrong moment, and a
# program with a fault in its timing may pass for the same reason. So there the result is
# PENDING, which is exit status 3: neither a pass nor a failure.
#
# The steps:
#   * every check of the comparison with the reference, the strict ones too, among them the
#     limit of 5 ms on the highest latency of replies that a server gives at once;
#   * the settings of phase A2 with their proposed targets (scripts/measure-reactor.py).
set -u
cd "$(dirname "$0")/.."
out=build/validation
mkdir -p "$out"
processors="$(nproc)"
load="$(cut -d' ' -f1 /proc/loadavg)"
controlled=1
if (( processors < 4 )); then
    echo "this host has $processors processors, and a controlled host has at least 4"
    controlled=0
fi
if awk -v minute="$load" 'BEGIN { exit !(minute > 0.5) }'; then
    echo "the load average of the last minute is $load: this host is not idle"
    controlled=0
fi
if (( ! controlled )) && [[ "${1:-}" != "--anyway" ]]; then
    echo "PENDING: nothing was measured"
    exit 3
fi

failed=0
step() {
    local name="$1"
    shift
    echo "== $name: $*"
    if "$@" > "$out/$name.log" 2>&1; then
        echo "   passed"
    else
        echo "   not passed: status $? (see $out/$name.log)"
        failed=1
    fi
    tail -n 4 "$out/$name.log" | sed 's/^/   | /'
}

step compare-probe-strict scripts/compare-probe.py --strict --runs 3
step measure-a2           scripts/measure-reactor.py --suite a2 --pin --seconds 20 --json "$out/measure-a2.json"

if (( ! controlled )); then
    echo "PENDING: this host is not fit for the suite; the figures are of this host and qualify nothing"
    exit 3
fi
if [[ $failed -eq 0 ]]; then
    echo "every step of the performance suite passed"
else
    echo "at least one step did NOT pass"
fi
exit $failed
