#!/usr/bin/env python3
"""Compares the Blood build with the Rust reference as probes of the same server.

The server is the reference's own fake NFS server (harness/src/bin/fakenfs.rs), started afresh
for each run with one behaviour: answering at once, after a delay, out of order, in fragments,
not for a while, or not at all. Each of the two programs then makes a counted run against it.
Two things are compared:

  * what the server saw: how many NULL calls, with which credential, and when each arrived;
  * what the program reported: the `null` row of its summary.

Counts must agree exactly. Times are compared within the tolerances below, which are written
down with their reasons. A scenario under "expected to differ" shows a gap of milestone 1 that
docs/compatibility.md lists; there the Blood build is held to what it documents.

    scripts/compare-probe.py [--runs N] [REFERENCE [BLOOD [FAKENFS]]]

Exit status 0 if every check passed, 1 if not. Run it on a machine that is otherwise idle: the
times are those of a loopback connection, and a busy CPU shows in them.
"""

import json
import os
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

INTERVAL_MS = 10
NFS_PROGRAM = 100003
NULL_PROCEDURE = 0

# --- Tolerances -----------------------------------------------------------------------------
#
# The middle time between two calls as the server saw them, against the interval asked for.
# Both programs wake for each send from epoll with a nanosecond timeout; half a millisecond is
# several times what either needs on an idle machine and far below the drift of a loop that
# waits for each reply (which would add the server's delay to every interval).
ARRIVAL_MEDIAN_TOLERANCE_MS = 0.5
# Drift: the middle time between two calls that are half a run apart, against half the count
# times the interval. A schedule kept by absolute times does not drift, whatever the server's
# delay; a client that waited for each reply would be off by the delay times half the count.
# The middle of many such spans is used, not the one span from the first call to the last,
# because that one moves by milliseconds when a single send is late, and on a busy machine one
# is (the reference failed that check as often as the Blood build did).
DRIFT_TOLERANCE_MS = 1.0
# The middle latency of one program against the other's on loopback.
MEDIAN_DIFFERENCE_TOLERANCE_MS = 0.3
# What a latency may exceed the server's own delay by: two trips over loopback, two wake-ups.
# The server sleeps to an exact moment, so no latency may be below its delay.
OVERHEAD_TOLERANCE_MS = 0.8
# Probes lost to a stalled server. Which probe is the first after the stall depends on where
# the 10 ms grid of the run falls against the window, and on the two sides of each deadline.
STALL_LOSS_TOLERANCE = 2
# The reference reads its percentiles off a histogram whose buckets are at most 0.1 % wide (three significant digits) and
# reports a bucket's upper edge; the Blood build reports exact values in this milestone.
HISTOGRAM_WIDTH = 0.001


def start_server(fakenfs, arguments):
    server = subprocess.Popen([fakenfs, *arguments], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    port = json.loads(server.stdout.readline())["port"]
    return server, port


def ask(server, command):
    server.stdin.write(command + "\n")
    server.stdin.flush()
    lines = []
    while True:
        line = json.loads(server.stdout.readline())
        if command == "connections" or line.get("end") == "calls":
            return lines if command == "calls" else line["connections"]
        lines.append(line)


def percentile(values, percent):
    """Nearest rank: the smallest value with at least `percent` of the values at or below it."""
    ordered = sorted(values)
    rank = max(1, -(-len(ordered) * percent // 100))
    return ordered[rank - 1]


def half_span(arrivals):
    """The middle time between two calls that are half the run apart, or None for a short run."""
    lag = len(arrivals) // 2
    if lag < 2:
        return None
    return statistics.median(arrivals[i + lag] - arrivals[i] for i in range(len(arrivals) - lag))


def one_run(program, fakenfs, server_arguments, client_arguments):
    """Runs `program` against a fresh server and returns what both sides have to say."""
    if server_arguments is None:
        server, port = None, 1  # a port where nothing listens
    else:
        server, port = start_server(fakenfs, server_arguments)
    try:
        run = subprocess.run(
            [program, "--interval", str(INTERVAL_MS), "--port", str(port), *client_arguments, "127.0.0.1"],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
        calls = ask(server, "calls") if server else []
        connections = ask(server, "connections") if server else 0
    finally:
        if server:
            server.stdin.close()
            server.wait(timeout=10)

    nulls = [c for c in calls if c["program"] == NFS_PROGRAM and c["procedure"] == NULL_PROCEDURE]
    arrivals = [c["at_us"] / 1000 for c in nulls]
    gaps = [b - a for a, b in zip(arrivals, arrivals[1:])]
    row = None
    for line in run.stdout.splitlines():
        fields = line.split()
        if fields[:1] == ["null"] and len(fields) == 11:
            row = fields
    if row is None:
        raise SystemExit(f"{program} printed no null row:\n{run.stdout}\n{run.stderr}")

    def ms(text):
        return None if text == "n/a" else float(text)

    return {
        "status": run.returncode,
        "stdout": run.stdout,
        "stderr": run.stderr,
        "probes": int(row[1]), "lost": int(row[2]), "errors": int(row[3]), "late": int(row[4]),
        "min": ms(row[5]), "p50": ms(row[6]), "p90": ms(row[7]), "p99": ms(row[8]), "max": ms(row[10]),
        "calls": len(calls),
        "null_calls": len(nulls),
        "flavors": sorted({c["credential_flavor"] for c in nulls}),
        "null_connections": len({c["connection"] for c in nulls}),
        "connections": connections,
        "gap_median": statistics.median(gaps) if gaps else None,
        # How far the time between two calls strayed from the interval: the 99th percentile
        # and the largest. For information; no check uses them.
        "gap_off_p99": percentile([abs(g - INTERVAL_MS) for g in gaps], 99) if gaps else None,
        "gap_off_max": max(abs(g - INTERVAL_MS) for g in gaps) if gaps else None,
        "span": arrivals[-1] - arrivals[0] if len(arrivals) > 1 else None,
        "half_span": half_span(arrivals),
    }


class Report:
    def __init__(self):
        self.failures = 0
        self.checks = 0

    def check(self, passed, text):
        self.checks += 1
        if not passed:
            self.failures += 1
        print(f"    {'ok  ' if passed else 'FAIL'}  {text}")

    def same(self, what, reference, blood):
        self.check(reference == blood, f"{what}: reference {reference}, Blood {blood}")

    def near(self, what, value, target, tolerance, who):
        passed = value is not None and abs(value - target) <= tolerance
        shown = "none" if value is None else f"{value:.3f}"
        self.check(passed, f"{who} {what}: {shown} ms, expected {target:.3f} +/- {tolerance} ms")

    def within(self, what, value, low, high, who):
        passed = value is not None and low <= value <= high
        shown = "none" if value is None else f"{value:.3f}"
        self.check(passed, f"{who} {what}: {shown} ms, expected {low:.3f} to {high:.3f} ms")


def both(report, results, check):
    for who in ("reference", "Blood"):
        check(who, results[who])


def counts_agree(report, r, count, lost):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check(x["status"] == 0, f"{who} exit status {x['status']}, expected 0")
        report.check((x["probes"], x["lost"], x["errors"]) == (count, lost, 0),
                     f"{who} reports probes/lost/errors {x['probes']}/{x['lost']}/{x['errors']}, expected {count}/{lost}/0")
        report.check(x["null_calls"] == count, f"{who}: the server saw {x['null_calls']} NULL calls, expected {count}")
    report.same("credential flavor of the NULL calls", r["reference"]["flavors"], r["Blood"]["flavors"])
    report.same("connections that carried the NULL calls", r["reference"]["null_connections"], r["Blood"]["null_connections"])


def schedule_holds(report, r, count):
    for who in ("reference", "Blood"):
        report.near("middle time between calls at the server", r[who]["gap_median"], INTERVAL_MS, ARRIVAL_MEDIAN_TOLERANCE_MS, who)
        report.near("middle time between calls half a run apart (no drift)", r[who]["half_span"], (count // 2) * INTERVAL_MS, DRIFT_TOLERANCE_MS, who)


def scenario_fast(report, r):
    counts_agree(report, r, 200, 0)
    schedule_holds(report, r, 200)
    difference = abs(r["reference"]["p50"] - r["Blood"]["p50"])
    report.check(difference <= MEDIAN_DIFFERENCE_TOLERANCE_MS,
                 f"middle latencies {r['reference']['p50']:.3f} and {r['Blood']['p50']:.3f} ms differ by {difference:.3f} ms, at most {MEDIAN_DIFFERENCE_TOLERANCE_MS} allowed")


def scenario_delayed(delay_ms, count):
    def check(report, r):
        counts_agree(report, r, count, 0)
        schedule_holds(report, r, count)
        for who in ("reference", "Blood"):
            edge = delay_ms * (1 + HISTOGRAM_WIDTH) if who == "reference" else delay_ms
            report.within("lowest latency", r[who]["min"], delay_ms, edge + OVERHEAD_TOLERANCE_MS, who)
            report.within("middle latency", r[who]["p50"], delay_ms, edge + OVERHEAD_TOLERANCE_MS, who)
    return check


def scenario_overtaking(report, r):
    counts_agree(report, r, 100, 0)
    schedule_holds(report, r, 100)
    for who in ("reference", "Blood"):
        report.within("lowest latency (a quick reply that overtook a slow one)", r[who]["min"], 0.0, OVERHEAD_TOLERANCE_MS, who)
        # Half the replies are slow, so the 90th percentile is one of them. It is used instead
        # of the highest latency, which is the one measurement of fifty that a busy machine
        # delayed most (by 2 to 11 ms in the runs that led to this note, for both programs).
        report.within("90th percentile (a slow reply)", r[who]["p90"], 25.0, 25.0 * (1 + HISTOGRAM_WIDTH) + OVERHEAD_TOLERANCE_MS, who)
        report.check(r[who]["max"] is not None and r[who]["max"] >= 25.0, f"{who} highest latency {r[who]['max']} ms is not below the server's delay of 25 ms")


def scenario_all_lost(report, r):
    counts_agree(report, r, 30, 30)
    schedule_holds(report, r, 30)
    for who in ("reference", "Blood"):
        report.check(r[who]["min"] is None and r[who]["max"] is None, f"{who} reports no latency for lost probes (n/a, not zero)")


def scenario_half_lost(report, r):
    counts_agree(report, r, 100, 50)
    schedule_holds(report, r, 100)
    for who in ("reference", "Blood"):
        report.within("highest latency (only quick replies count)", r[who]["max"], 0.0, 5.0, who)


def scenario_stall(report, r):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check(x["status"] == 0 and x["probes"] == 150 and x["errors"] == 0 and x["null_calls"] == 150,
                     f"{who}: status {x['status']}, probes {x['probes']}, errors {x['errors']}, NULL calls at the server {x['null_calls']}; expected 0, 150, 0, 150")
        # 400 ms without a reply and a timeout of 200 ms: the probes of the first 200 ms are lost.
        report.check(abs(x["lost"] - 20) <= STALL_LOSS_TOLERANCE, f"{who} lost {x['lost']} probes, expected 20 +/- {STALL_LOSS_TOLERANCE}")
        report.within("highest latency (the first probe that was answered after the stall)", x["max"], 180.0, 200.0 * (1 + HISTOGRAM_WIDTH), who)
    schedule_holds(report, r, 150)
    report.check(abs(r["reference"]["lost"] - r["Blood"]["lost"]) <= STALL_LOSS_TOLERANCE,
                 f"lost probes: reference {r['reference']['lost']}, Blood {r['Blood']['lost']}, at most {STALL_LOSS_TOLERANCE} apart")


def scenario_closed_port(report, r):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check((x["status"], x["probes"], x["lost"], x["errors"], x["min"]) == (0, 3, 3, 0, None),
                     f"{who}: status {x['status']}, probes/lost/errors {x['probes']}/{x['lost']}/{x['errors']}, lowest latency {x['min']}; expected 0, 3/3/0, none")
        report.check("cannot connect to 127.0.0.1:1: " in x["stderr"], f"{who} says on standard error that it cannot connect")


def scenario_server_closes(report, r):
    reference, blood = r["reference"], r["Blood"]
    report.check(reference["status"] == 0 and reference["null_connections"] > 1,
                 f"reference reconnects: NULL calls arrived on {reference['null_connections']} connections, {reference['lost']} of {reference['probes']} probes lost")
    report.check((blood["status"], blood["probes"], blood["lost"], blood["errors"]) == (0, 50, 45, 0),
                 f"Blood (no reconnecting until milestone 2): status {blood['status']}, probes/lost/errors {blood['probes']}/{blood['lost']}/{blood['errors']}; expected 0, 50/45/0")
    report.check(blood["null_calls"] == 5 and blood["null_connections"] == 1,
                 f"Blood sent {blood['null_calls']} NULL calls on {blood['null_connections']} connection; expected 5 on 1")
    report.check("the server closed the connection" in blood["stderr"], "Blood says on standard error that the server closed the connection")


# (name, what it shows, server arguments or None for no server, client arguments, checks)
SCENARIOS = [
    ("answers at once", "the plain case",
     [], ["--count", "200"], scenario_fast),
    ("answers after 5 ms", "a latency is the server's delay and no less; the schedule does not wait for replies",
     ["--null-delay-us", "5000"], ["--count", "200"], scenario_delayed(5.0, 200)),
    ("answers after 30 ms", "three calls are in flight at a time; a client that sent one at a time would take three times as long",
     ["--null-delay-us", "30000"], ["--count", "100"], scenario_delayed(30.0, 100)),
    ("every second answer after 25 ms", "replies overtake each other and are matched by XID",
     ["--slow-null-delay-us", "25000"], ["--count", "100"], scenario_overtaking),
    ("answers after the timeout", "a probe without a reply in time is lost and has no latency",
     ["--null-delay-us", "300000"], ["--count", "30", "--timeout", "100"], scenario_all_lost),
    ("every second answer after the timeout", "a late reply does not count, and does not disturb the next probe",
     ["--slow-null-delay-us", "300000"], ["--count", "100", "--timeout", "100"], scenario_half_lost),
    ("answers in fragments", "a reply in two fragments and three writes is one reply",
     ["--fragment-replies"], ["--count", "200"], scenario_fast),
    ("silent for 400 ms", "probes go out on time while the server is silent; those not answered in time are lost",
     ["--stall-after-ms", "600", "--stall-for-ms", "400"], ["--count", "150", "--timeout", "200"], scenario_stall),
    ("nothing listens", "a run against a closed port ends with every probe lost and status 0",
     None, ["--count", "3"], scenario_closed_port),
]

EXPECTED_TO_DIFFER = [
    ("closes after 5 calls", "the reference reconnects; the Blood build of milestone 1 does not, and says so",
     ["--close-after-calls", "5"], ["--count", "50"], scenario_server_closes),
]


def main():
    arguments = sys.argv[1:]
    runs = 1
    if arguments[:1] == ["--runs"]:
        runs = int(arguments[1])
        arguments = arguments[2:]
    programs = {
        "reference": arguments[0] if len(arguments) > 0 else os.path.join(HERE, "build/reference/release/nfspulse"),
        "Blood": arguments[1] if len(arguments) > 1 else os.path.join(HERE, "build/nfspulse"),
    }
    fakenfs = arguments[2] if len(arguments) > 2 else os.path.join(HERE, "harness/target/release/fakenfs")
    for program in (*programs.values(), fakenfs):
        if not os.access(program, os.X_OK):
            print(f"{program} is not there; build it first (see README.md)", file=sys.stderr)
            return 1

    report = Report()
    for run in range(runs):
        if runs > 1:
            print(f"===== run {run + 1} of {runs} =====")
        for title, scenarios in (("Expected to agree", SCENARIOS), ("Expected to differ (milestone 1)", EXPECTED_TO_DIFFER)):
            print(f"\n{title}")
            for name, shows, server_arguments, client_arguments, check in scenarios:
                print(f"\n  The server {name}: {shows}")
                results = {who: one_run(program, fakenfs, server_arguments, client_arguments) for who, program in programs.items()}
                for who, x in results.items():
                    def f(v):
                        return "n/a" if v is None else f"{v:.3f}"
                    print(f"    {who:9} probes {x['probes']} lost {x['lost']} errors {x['errors']} late {x['late']}"
                          f" | ms: min {f(x['min'])} p50 {f(x['p50'])} p90 {f(x['p90'])} p99 {f(x['p99'])} max {f(x['max'])}"
                          f" | server: {x['null_calls']} NULL calls, gap {f(x['gap_median'])} (off by p99 {f(x['gap_off_p99'])}, max {f(x['gap_off_max'])}), span {f(x['span'])}, {x['connections']} connections")
                check(report, results)

    print(f"\n{report.checks} checks, {report.failures} failed")
    return 1 if report.failures else 0


if __name__ == "__main__":
    sys.exit(main())
