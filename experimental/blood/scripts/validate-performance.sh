#!/usr/bin/env bash
# The strict performance suite: how punctual the program is, and what it costs.
#
#     scripts/validate-performance.sh              # measures nothing on a host that is not fit for it
#     scripts/validate-performance.sh --anyway     # runs all the same; the result is PENDING at best
#     scripts/validate-performance.sh --self-test  # tries this script with made-up steps
#
# Exit status:
#
#     0  qualified: every mandatory criterion was measured on a controlled host, and was met
#     1  failed: an exact check failed, on whatever host; or a limit was missed on a controlled
#        one; or something that should have been measured was not
#     3  pending: nothing failed that this host can decide, and it cannot decide the rest
#
# scripts/qualification.py says what a controlled host is. It is looked at before the suite
# begins, and again during and after each step: a host that was idle at the beginning and busy
# later qualifies nothing. On such a host a correct program misses these limits whenever
# something else was given the processor at the wrong moment, and a program with a fault in its
# timing may pass for the same reason. So there the result is neither a pass nor a failure.
#
# The steps:
#   * every check of the comparison with the reference, the strict ones too, among them the
#     limit of 5 ms on the highest latency of replies that a server gives at once;
#   * the settings of phase A2 with their proposed targets (scripts/measure-reactor.py), which
#     judges the host for each of its runs itself.
set -u
cd "$(dirname "$0")/.."

# Every way a step can end, with programs that only end with the status they are told to.
self_test() {
    local stand_ins wrong=0
    stand_ins="$(mktemp -d)"
    trap 'rm -rf "$stand_ins"' RETURN
    # The real rules, with a host that is as the test says instead of the one this runs on.
    cat > "$stand_ins/qualification.py" <<'PYTHON'
#!/usr/bin/env python3
import os, subprocess, sys
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.getcwd(), "scripts"))
import qualification
if sys.argv[1] == "--check":
    sys.exit(int(os.environ["AT_FIRST"]))
if sys.argv[1] == "--watch":
    sys.exit(qualification.judged_by_host(subprocess.run(sys.argv[2:]).returncode, ["busy"] if os.environ["DURING"] == "busy" else []))
sys.exit(qualification.main())
PYTHON
    printf '#!/bin/sh\nexit "$COMPARED"\n' > "$stand_ins/compare-probe.py"
    printf '#!/bin/sh\nexit "$MEASURED"\n' > "$stand_ins/measure-reactor.py"
    chmod +x "$stand_ins"/*.py
    # expect NAME WANTED AT_FIRST DURING COMPARED MEASURED [OPTION]
    expect() {
        local name="$1" wanted="$2" got
        AT_FIRST="$3" DURING="$4" COMPARED="$5" MEASURED="$6" STAND_INS="$stand_ins" scripts/validate-performance.sh ${7:-} > "$stand_ins/said" 2>&1
        got=$?
        if [[ $got -eq $wanted ]]; then
            echo "  ok    $name: $got"
        else
            echo "  WRONG $name: $got, expected $wanted"
            sed 's/^/        | /' "$stand_ins/said"
            wrong=1
        fi
    }
    expect "a controlled host, all met"                                0 0 quiet 0 0
    expect "a controlled host, a strict check of the comparison missed" 1 0 quiet 4 0
    expect "a controlled host, an exact check of the comparison failed" 1 0 quiet 1 0
    expect "a controlled host, a target missed"                        1 0 quiet 0 1
    expect "a host that became busy during the comparison"             3 0 busy  0 0
    expect "the same, and a strict check missed"                       3 0 busy  4 0
    expect "the same, and an exact check failed"                       1 0 busy  1 0
    expect "a run of the measurements was disturbed"                   3 0 quiet 0 3
    expect "the measurements are pending and the comparison failed"    1 0 quiet 1 3
    expect "the measurements could not be run"                         1 0 quiet 0 127
    expect "a host that is not fit: nothing is run"                    3 3 quiet 1 1
    expect "the same with --anyway, all met"                           3 3 quiet 0 0 --anyway
    expect "the same with --anyway, a failure that any host can decide" 1 3 busy 0 1 --anyway
    expect "an option that there is not"                               2 0 quiet 0 0 --no-such
    if [[ $wrong -eq 0 ]]; then
        echo "every made-up suite came to what it should"
    else
        echo "at least one made-up suite was judged WRONGLY"
    fi
    return $wrong
}

case "${1:-}" in
    "" | --anyway) ;;
    --self-test)
        self_test
        exit $?
        ;;
    *)
        echo "usage: scripts/validate-performance.sh [--anyway | --self-test]" >&2
        exit 2
        ;;
esac

programs=scripts
out=build/validation
if [[ -n "${STAND_INS:-}" ]]; then
    programs="$STAND_INS"
    out="$STAND_INS"
    echo "the programs are stand-ins from $STAND_INS: this is a self-test and qualifies nothing"
fi
mkdir -p "$out"

"$programs/qualification.py" --check
at_first=$?
if [[ $at_first -ne 0 && "${1:-}" != "--anyway" ]]; then
    echo "PENDING: nothing was measured"
    exit 3
fi

# What each part came to. The host as it was at the beginning is one of them.
statuses=("$at_first")
step() {
    local name="$1" status
    shift
    echo "== $name: $*"
    "$@" > "$out/$name.log" 2>&1
    status=$?
    statuses+=("$status")
    case $status in
        0) echo "   qualified" ;;
        3) echo "   PENDING (see $out/$name.log)" ;;
        *) echo "   FAILED with status $status (see $out/$name.log)" ;;
    esac
    tail -n 4 "$out/$name.log" | sed 's/^/   | /'
}

step compare-probe-strict "$programs/qualification.py" --watch "$programs/compare-probe.py" --strict --runs 3
step measure-a2           "$programs/measure-reactor.py" --suite a2 --pin --seconds 20 --json "$out/measure-a2.json"

echo -n "the performance suite: "
"$programs/qualification.py" --combine "${statuses[@]}"
