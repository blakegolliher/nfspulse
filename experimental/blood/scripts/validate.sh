#!/usr/bin/env bash
# Runs what the validation record of a phase needs, in order, and keeps the whole output of
# each step in build/validation/. Prints the last lines of each step and whether it passed.
#
# Two things are not part of this and are run separately: the mutation check
# (scripts/mutation-check.py), which takes more than an hour, and the measurements with many
# servers (scripts/measure-reactor.py), which need the machine to themselves.
#
# Run this on a machine that is otherwise idle. The Rust baseline tests and the probe comparison
# measure real time on loopback.
set -u
cd "$(dirname "$0")/.."
out=build/validation
mkdir -p "$out"
failed=0

step() {
    local name="$1"
    shift
    echo "== $name: $*"
    if "$@" > "$out/$name.log" 2>&1; then
        echo "   passed"
    else
        echo "   FAILED with status $? (see $out/$name.log)"
        failed=1
    fi
    tail -n 4 "$out/$name.log" | sed 's/^/   | /'
}

step build              scripts/build.sh
step blood-tests        scripts/test.sh
step build-reference    scripts/build-reference.sh
# The reference's own tests, built into this directory's target so the root's is not touched.
step rust-baseline      bash -c 'cd ../.. && cargo test --locked --offline --target-dir experimental/blood/build/reference'
step reference-vectors  scripts/check-reference-vectors.sh
# The ledger's size limit, searched over every placement of stalls in a small model of the loop.
step ring-bound-search  scripts/ring-bound-search.py
step compare-cli        scripts/compare-cli.py
# The comparison's own timetable checks, on made-up arrival times with known defects.
step compare-self-test  scripts/compare-probe.py --self-test
step compare-probe      scripts/compare-probe.py --runs 3
step experiments        bash -c 'cd experiments && blood check && blood test && cd term && blood test'

if [[ $failed -eq 0 ]]; then
    echo "every step passed"
else
    echo "at least one step FAILED"
fi
exit $failed
