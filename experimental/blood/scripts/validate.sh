#!/usr/bin/env bash
# The correctness suite: everything that must pass whatever else the machine is doing. Runs
# the steps in order, keeps the whole output of each in build/validation/, and prints the last
# lines of each step and whether it passed.
#
# No step here judges how punctual the program was. What a program did is exact: how many
# probes, what became of each, what the servers saw, how it ended. When it did it depends on
# the machine, and is judged by scripts/validate-performance.sh, on a host that is fit for it.
# Two steps do use real time. The Rust reference's own tests do, as their authors wrote them.
# And scripts/output-and-signals.py has time limits, which are the program's own rules (five
# seconds for everything that is left after a signal, a second to end) with seconds to spare.
#
# Three things are not part of this and are run separately: the mutation check
# (scripts/mutation-check.py), which takes long; the soak (scripts/soak.py), an hour or more;
# and the real behaviour of TCP_USER_TIMEOUT (scripts/user-timeout-behaviour.py), which needs
# sudo.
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
# The ledger's size limit, searched over every placement of stalls in a small model of the
# loop, and the same search with a wrong rule, which it must notice.
step ring-bound-search  scripts/ring-bound-search.py
step ring-bound-wrong   scripts/ring-bound-search.py --weaker-check
step compare-cli        scripts/compare-cli.py
# The comparison's own timetable checks, on made-up arrival times with known defects.
step compare-self-test  scripts/compare-probe.py --self-test
# What the performance suite makes of good, bad, pending and missing measurements, on made-up
# ones. This judges the judges, not the program, so it belongs here and not in that suite.
step qualification-self-test scripts/qualification.py --self-test
step measure-self-test  scripts/measure-reactor.py --self-test
step performance-self-test scripts/validate-performance.sh --self-test
# The exact checks count; the timing checks are run as notes.
step compare-probe      scripts/compare-probe.py --accounting --runs 3
# The JSON lines of both programs at the same time, and how such a run ends.
step compare-json       scripts/compare-json.py
step output-and-signals scripts/output-and-signals.py
# The port mapper at port 111 and source ports below 1024, in a network of the script's own.
step privileged-ports   scripts/privileged-ports.py
step experiments        bash -c 'cd experiments && blood check && blood test && cd term && blood test'

if [[ $failed -eq 0 ]]; then
    echo "every step of the correctness suite passed"
else
    echo "at least one step FAILED"
fi
exit $failed
