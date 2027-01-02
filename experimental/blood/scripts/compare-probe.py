#!/usr/bin/env python3
"""Compares the Blood build with the Rust reference as probes of the same server.

The server is the reference's own fake NFS server (harness/src/bin/fakenfs.rs), started afresh
for each run with one behaviour: answering at once, after a delay, out of order, in fragments,
not for a while, or not at all. Each of the two programs then makes a counted run against it.
Two things are compared:

  * what the server saw: how many NULL calls and, in runs with an export, how many GETATTR, MNT
    and UMNT calls, with which credential, and when each arrived;
  * what the program reported: the `null` and `getattr` rows of its summary, and where a run is
    refused, its words and its exit status.

Counts must agree exactly. Times are compared within the tolerances below, which are written
down with their reasons.

Beside the statistics there is a check of the slots one by one (`shifted_slots`): a slot that
was left out and made up for later leaves the totals, the middle values and the shares as they
were, and shows only in which slots the calls arrived.

    scripts/compare-probe.py [--runs N] [--accounting | --strict] [REFERENCE [BLOOD [FAKENFS]]]
    scripts/compare-probe.py --self-test

Exit status 0 if every check that counts passed, 1 if an exact check failed, 4 if every exact
check passed and a timing check that counts did not. Only the exact ones hold on any machine:
whoever runs this on a machine that is not controlled can tell the two apart by the status
(scripts/qualification.py does).

There are three kinds of checks, and the options say which of them count:

  * Exact ones: exit statuses, how many probes were reported and what became of them, how
    many calls the server saw and with which credential. They say nothing about when anything
    happened, so they hold however the machine schedules the programs. They always count.
  * Timing checks on statistics that one delayed wake-up cannot move (a median, a share of
    the calls). For a correct program they hold on a machine that is doing other work, but
    not on one that is overloaded. They count unless --accounting is given.
  * Strict timing checks on single measurements (the one span from the first call to the
    last, the highest latency, the latest call). They are sharper, and they fail for a correct
    program whenever the machine held it up once. They count with --strict only. One of them
    is the limit of 5 ms on the highest latency of replies that a server gives at once.

A check that does not count is run all the same and shown as a note, and the notes that did
not hold are counted apart for each program.

--accounting is for the correctness suite (scripts/validate.sh), which must pass whatever else
the machine is doing. --strict is for the performance suite (scripts/validate-performance.sh),
on a machine that is otherwise idle.

--self-test runs the timetable checks on made-up arrival times with known defects (a slot left
out, a drifting interval, a client that waits for each reply) and says whether each was judged
as it should be. It needs none of the programs. One of its cases is a defect that the ordinary
checks are known not to see, a slot left out within the last three calls of a run, so that the
limit is on record.
"""

import contextlib
import io
import json
import os
import re
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# The exit status when only timing checks failed. scripts/qualification.py has the same.
ONLY_TIMING = 4

INTERVAL_MS = 10
NFS_PROGRAM = 100003
NULL_PROCEDURE = 0
GETATTR_PROCEDURE = 1
MOUNT_PROGRAM = 100005
MNT_PROCEDURE = 1
UMNT_PROCEDURE = 3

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
# How far behind its slot of the timetable a call may arrive and still be "on time", and the
# share of the calls that must be. A call is measured against the most punctual call of its
# run, since a program can send late but not early. A timetable that slipped (a slot left out,
# a restart of the grid) puts every later call a whole interval behind, which this catches
# unless the slip is within the last few calls; the median checks above do not see a slip at
# all. On the loaded machine of the development runs, both programs had up to 11 % of their
# sends more than 1 ms late, and a few per cent more than 3 ms.
ON_TIME_MS = 3.0
ON_TIME_SHARE = 0.85
# The highest latency of a run in which every second reply comes at once and the others after
# the timeout: only the quick ones count. 5 ms is many times what a reply on loopback takes,
# and far below the timeout of that run. It is one measurement, the worst of fifty, so it is a
# strict check: see the three kinds of checks at the top.
QUICK_REPLY_LIMIT_MS = 5.0
# The timeout of that run, which no latency that counts can be above.
HALF_LOST_TIMEOUT_MS = 100.0
# The share does not see a slip within the last 15 % of a run, nor a jump ahead within the
# first 15 %. So the most punctual of the first few calls, and of the last few, must be on time
# as well. That leaves a slip within the last four calls unseen, and only a stall of more than
# 40 ms at the very start or end of a run fails it for a correct program.
# docs/validation-a0.md has how late the latest call was on the development machine.
EDGE_CALLS = 5
# The check of single slots. A call belongs to the slot in whose interval it arrived, and a
# call that arrived up to this much before a slot's time is taken for that slot's: the time of
# slot 0 is fitted to the most punctual call, and the others have the jitter of the loopback.
SLOT_GUARD_MS = 1.0
# Slots in a row that may each bring exactly one call while the run is a slot or more behind
# its timetable. A client that was held up sends nothing for a while and then everything that
# is overdue at once: it is behind, but it does not go on at one call a slot. Two such slots
# in a row can come about when a late call and the next one straddle the end of an interval.
# From three on, the timetable has moved: a slot was left out.
SHIFTED_SLOTS = 2
# Strict: time from the first call to the last, against (count - 1) x interval.
SPAN_TOLERANCE_MS = 3.0
# The middle latency of one program against the other's on loopback.
MEDIAN_DIFFERENCE_TOLERANCE_MS = 0.3
# What a latency may exceed the server's own delay by: two trips over loopback, two wake-ups.
# The server sleeps to an exact moment, so no latency may be below its delay.
OVERHEAD_TOLERANCE_MS = 0.8
# Probes lost to a stalled server. Which probe is the first after the stall depends on where
# the 10 ms grid of the run falls against the window, and on the two sides of each deadline.
STALL_LOSS_TOLERANCE = 2
# The same for the server that closes its connection: a slot that is due within a fraction of
# a millisecond of the moment the client connects again is lost or sent.
CLOSE_LOSS_TOLERANCE = 1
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


def lateness(arrivals):
    """How far behind its slot each call arrived, in ms, with the most punctual call as zero."""
    offsets = [at - index * INTERVAL_MS for index, at in enumerate(arrivals)]
    base = min(offsets)
    return [offset - base for offset in offsets]


def shifted_slots(arrivals, count):
    """Looks at the slots one by one for a timetable that moved.

    Returns the longest row of slots in each of which exactly one call arrived while fewer
    calls had arrived than slots had come due, and the slot at which that row began.
    """
    if not arrivals:
        return 0, None
    base = min(at - index * INTERVAL_MS for index, at in enumerate(arrivals))
    in_slot = {}
    for at in arrivals:
        slot = int((at - base + SLOT_GUARD_MS) // INTERVAL_MS)
        in_slot[slot] = in_slot.get(slot, 0) + 1
    longest, longest_from, row, arrived = 0, None, 0, 0
    for slot in range(count):
        arrived += in_slot.get(slot, 0)
        if arrived < slot + 1 and in_slot.get(slot, 0) == 1:
            row += 1
            if row > longest:
                longest, longest_from = row, slot - row + 1
        else:
            row = 0
    return longest, longest_from


def timetable_verdicts(arrivals, count):
    """Judges the arrival times of one run against the timetable of `count` calls.

    Returns two lists of (passed, sentence): the ordinary checks and the strict ones.
    """
    def near(what, value, target, tolerance):
        passed = value is not None and abs(value - target) <= tolerance
        shown = "none" if value is None else f"{value:.3f}"
        return passed, f"{what}: {shown} ms, expected {target:.3f} +/- {tolerance} ms"

    gaps = [b - a for a, b in zip(arrivals, arrivals[1:])]
    ordinary = [
        near("middle time between calls at the server", statistics.median(gaps) if gaps else None, INTERVAL_MS, ARRIVAL_MEDIAN_TOLERANCE_MS),
        near("middle time between calls half a run apart (no drift)", half_span(arrivals), (count // 2) * INTERVAL_MS, DRIFT_TOLERANCE_MS),
    ]
    strict = [
        near("time from the first call to the last", arrivals[-1] - arrivals[0] if len(arrivals) > 1 else None, (count - 1) * INTERVAL_MS, SPAN_TOLERANCE_MS),
    ]
    if arrivals:
        late = lateness(arrivals)
        on_time = sum(1 for l in late if l <= ON_TIME_MS)
        share = on_time / len(late)
        ordinary.append((len(arrivals) == count and share >= ON_TIME_SHARE,
                         f"{on_time} of {len(late)} calls arrived within {ON_TIME_MS} ms of their slot in the timetable; {count} calls and at least {ON_TIME_SHARE:.0%} of them expected"))
        first, last = min(late[:EDGE_CALLS]), min(late[-EDGE_CALLS:])
        ordinary.append((first <= ON_TIME_MS and last <= ON_TIME_MS,
                         f"the most punctual of the first {EDGE_CALLS} calls arrived {first:.3f} ms behind its slot, and of the last {EDGE_CALLS} {last:.3f} ms; at most {ON_TIME_MS} ms allowed for each"))
        longest, since = shifted_slots(arrivals, count)
        where = "" if since is None else f", from slot {since}"
        ordinary.append((len(arrivals) == count and longest <= SHIFTED_SLOTS,
                         f"slot by slot: {len(arrivals)} calls for {count} slots, and the calls came one to a slot while a slot or more behind the timetable"
                         f" for {longest} slots in a row{where}; {count} calls and at most {SHIFTED_SLOTS} such slots allowed (more means a slot was left out)"))
        strict.append((len(arrivals) == count and max(late) <= ON_TIME_MS,
                       f"the latest of {len(late)} calls arrived {max(late):.3f} ms behind its slot; {count} calls and at most {ON_TIME_MS} ms allowed"))
    else:
        ordinary.append((False, "no calls arrived"))
    return ordinary, strict


def without_numbers(text):
    """`text` without what the two programs may say differently: the number of a system error,
    which the Blood build leaves out (docs/decisions/0012, decision 2)."""
    return re.sub(r" \(os error \d+\)", "", text)


def one_run(program, fakenfs, server_arguments, client_arguments):
    """Runs `program` against a fresh server and returns what both sides have to say.

    `PORT` among the client's arguments stands for the server's port.
    """
    if server_arguments is None:
        server, port = None, 1  # a port where nothing listens
    else:
        server, port = start_server(fakenfs, server_arguments)
    try:
        run = subprocess.run(
            [program, "--interval", str(INTERVAL_MS), "--port", str(port),
             *(str(port) if argument == "PORT" else argument for argument in client_arguments), "127.0.0.1"],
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
    getattrs = [c for c in calls if c["program"] == NFS_PROGRAM and c["procedure"] == GETATTR_PROCEDURE]
    mounts = [c for c in calls if c["program"] == MOUNT_PROGRAM]
    asked = {
        "getattr_calls": len(getattrs),
        "getattr_arrivals": [c["at_us"] / 1000 for c in getattrs],
        "getattr_connections": len({c["connection"] for c in getattrs}),
        "nfs_connections": len({c["connection"] for c in nulls + getattrs}),
        "mount_connections": len({c["connection"] for c in mounts}),
        "mount_calls": [c["procedure"] for c in mounts],
        # Who asks: the flavor of the credential, and the user and the group it names.
        "getattr_identities": sorted({(c["credential_flavor"], c["uid"], c["gid"]) for c in getattrs}),
        "mount_identities": sorted({(c["credential_flavor"], c["uid"], c["gid"]) for c in mounts}),
    }
    rows = {}
    layers = None
    for line in run.stdout.splitlines():
        fields = line.split()
        if fields[:1] in (["null"], ["getattr"]) and len(fields) == 11:
            rows[fields[0]] = fields
        if fields[:1] == ["layers"]:
            layers = fields[1::2]
    said = {"status": run.returncode, "stdout": run.stdout, "stderr": run.stderr,
            "words": without_numbers(run.stderr).replace(f":{port}", ":PORT").replace(f"port {port}", "port PORT"), "layers": layers}
    if "null" not in rows:
        if run.stdout or run.returncode == 0:
            raise SystemExit(f"{program} printed no null row:\n{run.stdout}\n{run.stderr}")
        # A run that was refused before it began.
        return {**said, **asked, "null_calls": len(nulls), "refused": True}

    def ms(text):
        return None if text == "n/a" else float(text)

    def figures(row):
        return {"probes": int(row[1]), "lost": int(row[2]), "errors": int(row[3]), "late": int(row[4]),
                "min": ms(row[5]), "p50": ms(row[6]), "p90": ms(row[7]), "p99": ms(row[8]), "max": ms(row[10])}

    return {
        **said,
        **asked,
        "refused": False,
        "getattr": figures(rows["getattr"]) if "getattr" in rows else None,
        **figures(rows["null"]),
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
        "arrivals": arrivals,
        "late_max": max(lateness(arrivals)) if arrivals else None,
    }


class Report:
    """`mode` is "accounting", "ordinary" or "strict": which kinds of checks count."""

    def __init__(self, mode):
        self.mode = mode
        self.failures = 0
        # Those of the failures that are timing checks.
        self.timing_failures = 0
        self.checks = 0
        # Checks that were run as notes, and how many of them did not hold, by kind and program.
        self.notes = {kind: {"reference": 0, "Blood": 0, "both": 0} for kind in ("timing", "strict")}
        self.notes_not_held = {kind: {"reference": 0, "Blood": 0, "both": 0} for kind in ("timing", "strict")}

    def check(self, passed, text):
        """An exact check: it always counts."""
        self.checks += 1
        if not passed:
            self.failures += 1
        print(f"    {'ok  ' if passed else 'FAIL'}  {text}")

    def note(self, kind, passed, text, who):
        self.notes[kind][who] += 1
        if not passed:
            self.notes_not_held[kind][who] += 1
        print(f"    note  {text} ({kind}: {'holds' if passed else 'does not hold'})")

    def timed(self, passed, text, who="both"):
        """A timing check on a statistic: it counts unless only the accounting does."""
        if self.mode == "accounting":
            self.note("timing", passed, text, who)
        else:
            self.check(passed, text)
            self.timing_failures += not passed

    def strict_check(self, passed, text, who):
        """A check on a single measurement: counted with --strict, shown as a note without."""
        if self.mode == "strict":
            self.check(passed, f"{who} {text} (strict)")
            self.timing_failures += not passed
        else:
            self.note("strict", passed, f"{who} {text}", who)

    def status(self):
        """0 if all that counts passed, 1 if an exact check failed, 4 if only timing checks did."""
        if not self.failures:
            return 0
        return ONLY_TIMING if self.failures == self.timing_failures else 1

    def same(self, what, reference, blood):
        self.check(reference == blood, f"{what}: reference {reference}, Blood {blood}")

    def near(self, what, value, target, tolerance, who):
        passed = value is not None and abs(value - target) <= tolerance
        shown = "none" if value is None else f"{value:.3f}"
        self.timed(passed, f"{who} {what}: {shown} ms, expected {target:.3f} +/- {tolerance} ms", who)

    def within(self, what, value, low, high, who):
        passed = value is not None and low <= value <= high
        shown = "none" if value is None else f"{value:.3f}"
        self.timed(passed, f"{who} {what}: {shown} ms, expected {low:.3f} to {high:.3f} ms", who)

    def strict_within(self, what, value, low, high, who):
        passed = value is not None and low <= value <= high
        shown = "none" if value is None else f"{value:.3f}"
        self.strict_check(passed, f"{what}: {shown} ms, expected {low:.3f} to {high:.3f} ms", who)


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


def schedule_holds(report, r, count, arrivals="arrivals"):
    for who in ("reference", "Blood"):
        ordinary, strict = timetable_verdicts(r[who][arrivals], count)
        # How many calls arrived is exact, and `counts_agree` has it. When they arrived is not.
        for passed, text in ordinary:
            report.timed(passed, f"{who} {text}", who)
        for passed, text in strict:
            report.strict_check(passed, text, who)


def scenario_fast(report, r):
    counts_agree(report, r, 200, 0)
    schedule_holds(report, r, 200)
    difference = abs(r["reference"]["p50"] - r["Blood"]["p50"])
    report.timed(difference <= MEDIAN_DIFFERENCE_TOLERANCE_MS,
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
        highest = 25.0 * (1 + HISTOGRAM_WIDTH) + OVERHEAD_TOLERANCE_MS
        report.strict_check(r[who]["max"] is not None and r[who]["max"] <= highest,
                            f"highest latency (a slow reply): {r[who]['max']} ms, at most {highest:.3f} ms allowed", who)


def scenario_all_lost(report, r):
    counts_agree(report, r, 30, 30)
    schedule_holds(report, r, 30)
    for who in ("reference", "Blood"):
        report.check(r[who]["min"] is None and r[who]["max"] is None, f"{who} reports no latency for lost probes (n/a, not zero)")


def scenario_half_lost(report, r):
    counts_agree(report, r, 100, 50)
    schedule_holds(report, r, 100)
    for who in ("reference", "Blood"):
        # One measurement, the highest of fifty, so a strict check: a machine that holds the
        # program up once for 5 ms fails it. The limit is the one this check always had.
        report.strict_within("highest latency (only quick replies count)", r[who]["max"], 0.0, QUICK_REPLY_LIMIT_MS, who)
        # What holds on any machine: no reply that counted took as long as the timeout.
        # The reference reports the upper edge of a histogram bucket, which can be that much
        # above the latency itself.
        report.check(r[who]["max"] is not None and r[who]["max"] <= HALF_LOST_TIMEOUT_MS * (1 + HISTOGRAM_WIDTH),
                     f"{who} highest latency {r[who]['max']} ms, and no answered probe can have taken longer than the timeout of {HALF_LOST_TIMEOUT_MS} ms")


def scenario_stall(report, r):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check(x["status"] == 0 and x["probes"] == 150 and x["errors"] == 0 and x["null_calls"] == 150,
                     f"{who}: status {x['status']}, probes {x['probes']}, errors {x['errors']}, NULL calls at the server {x['null_calls']}; expected 0, 150, 0, 150")
        # 400 ms without a reply and a timeout of 200 ms: the probes of the first 200 ms are lost.
        report.timed(abs(x["lost"] - 20) <= STALL_LOSS_TOLERANCE, f"{who} lost {x['lost']} probes, expected 20 +/- {STALL_LOSS_TOLERANCE}", who)
        report.within("highest latency (the first probe that was answered after the stall)", x["max"], 180.0, 200.0 * (1 + HISTOGRAM_WIDTH), who)
    schedule_holds(report, r, 150)
    report.timed(abs(r["reference"]["lost"] - r["Blood"]["lost"]) <= STALL_LOSS_TOLERANCE,
                 f"lost probes: reference {r['reference']['lost']}, Blood {r['Blood']['lost']}, at most {STALL_LOSS_TOLERANCE} apart")


def scenario_closed_port(report, r):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check((x["status"], x["probes"], x["lost"], x["errors"], x["min"]) == (0, 3, 3, 0, None),
                     f"{who}: status {x['status']}, probes/lost/errors {x['probes']}/{x['lost']}/{x['errors']}, lowest latency {x['min']}; expected 0, 3/3/0, none")
        report.check("cannot connect to 127.0.0.1:1: " in x["stderr"], f"{who} says on standard error that it cannot connect")


def scenario_server_closes(report, r):
    # Fifty slots, 10 ms apart. The server answers five calls and closes the connection. The
    # client waits 250 ms and connects again; the slot that is due at that moment is lost with
    # the ones before it, so the next call leaves 260 ms after the fifth. Five more calls, and
    # the second wait of 250 ms ends after the last slot: ten calls in all, forty slots lost.
    note = "127.0.0.1: the server closed the connection; reconnecting in 250 ms"
    for who in ("reference", "Blood"):
        x = r[who]
        report.check((x["status"], x["probes"], x["errors"]) == (0, 50, 0),
                     f"{who}: status {x['status']}, probes {x['probes']}, errors {x['errors']}; expected 0, 50, 0")
        report.timed(abs(x["lost"] - 40) <= CLOSE_LOSS_TOLERANCE, f"{who} lost {x['lost']} probes, expected 40 +/- {CLOSE_LOSS_TOLERANCE}", who)
        report.check(x["null_calls"] == x["probes"] - x["lost"],
                     f"{who}: the server saw {x['null_calls']} NULL calls, and {x['probes'] - x['lost']} probes were answered; every call that was sent was answered")
        # Two connections and two closes when the waits of 250 ms fall where the comment above
        # says, which a machine that holds the program up can move.
        report.timed(x["null_connections"] == 2, f"{who}: NULL calls arrived on {x['null_connections']} connections, expected 2", who)
        said = x["stderr"].count(note)
        report.timed(said == 2, f"{who} says {said} times on standard error that the server closed the connection and that it reconnects in 250 ms; expected 2", who)
        report.check(said >= 1 and x["null_connections"] >= 2, f"{who} says at least once that the server closed the connection ({said}), and went on with another ({x['null_connections']} connections carried NULL calls)")
        arrivals = x["arrivals"]
        pause = arrivals[5] - arrivals[4] if len(arrivals) > 5 else None
        report.within("from the last call of the first connection to the first of the second", pause, 250.0, 260.0 + ON_TIME_MS, who)
    report.timed(abs(r["reference"]["lost"] - r["Blood"]["lost"]) <= CLOSE_LOSS_TOLERANCE,
                 f"lost probes: reference {r['reference']['lost']}, Blood {r['Blood']['lost']}, at most {CLOSE_LOSS_TOLERANCE} apart")


# What a run against the fake server's export needs. The server answers MOUNT on its NFS port.
WITH_EXPORT = ["--export", "/export", "--mount-port", "PORT"]


def getattr_counts_agree(report, r, count, lost, errors):
    """The exact checks of the GETATTR probes and of how their file handle was fetched."""
    for who in ("reference", "Blood"):
        x = r[who]
        row = x["getattr"]
        got = None if row is None else (row["probes"], row["lost"], row["errors"])
        report.check(got == (count, lost, errors), f"{who} reports getattr probes/lost/errors {got}, expected {(count, lost, errors)}")
        report.check(x["layers"] == ["network", "rpc", "metadata"], f"{who} names the layers {x['layers']}")
        report.check(x["getattr_calls"] == count, f"{who}: the server saw {x['getattr_calls']} GETATTR calls, expected {count}")
        report.check(x["nfs_connections"] == x["null_connections"] == x["getattr_connections"],
                     f"{who}: NULL and GETATTR calls share their connections ({x['null_connections']}, {x['getattr_connections']}, {x['nfs_connections']} together)")
        report.check(x["mount_calls"] == [MNT_PROCEDURE, UMNT_PROCEDURE] and x["mount_connections"] == 1,
                     f"{who}: the MOUNT service was asked {x['mount_calls']} on {x['mount_connections']} connection(s), expected MNT and then UMNT on one")
        flavors = [identity[0] for identity in x["getattr_identities"] + x["mount_identities"]]
        report.check(flavors == [1, 1], f"{who}: GETATTR and MOUNT calls carry an AUTH_SYS credential (flavors {flavors})")
    report.same("who asks, in the GETATTR calls", r["reference"]["getattr_identities"], r["Blood"]["getattr_identities"])
    report.same("who asks, in the MOUNT calls", r["reference"]["mount_identities"], r["Blood"]["mount_identities"])


def scenario_export(report, r):
    counts_agree(report, r, 100, 0)
    getattr_counts_agree(report, r, 100, 0, 0)
    schedule_holds(report, r, 100)
    schedule_holds(report, r, 100, "getattr_arrivals")
    for who in ("reference", "Blood"):
        x = r[who]
        pairs = [after - before for before, after in zip(x["arrivals"], x["getattr_arrivals"])]
        report.near("middle time from a NULL call to the GETATTR call of the same slot", statistics.median(pairs) if pairs else None,
                    INTERVAL_MS / 2, ARRIVAL_MEDIAN_TOLERANCE_MS, who)
        row = x["getattr"]
        if row is not None:
            edge = 3.0 * (1 + HISTOGRAM_WIDTH) + OVERHEAD_TOLERANCE_MS
            report.within("lowest latency of GETATTR", row["min"], 3.0, edge, who)
            report.within("middle latency of GETATTR", row["p50"], 3.0, edge, who)
            report.check(row["min"] is not None and row["min"] >= 3.0, f"{who} no GETATTR was answered sooner than the server's delay of 3 ms ({row['min']})")


def scenario_getattr_fails(report, r):
    counts_agree(report, r, 30, 0)
    getattr_counts_agree(report, r, 30, 0, 30)
    for who in ("reference", "Blood"):
        row = r[who]["getattr"]
        report.check(row is not None and row["max"] is None, f"{who} reports no latency for probes that the server refused")
    report.same("what is said on standard error", r["reference"]["words"], r["Blood"]["words"])


def scenario_getattr_lost(report, r):
    counts_agree(report, r, 30, 0)
    getattr_counts_agree(report, r, 30, 30, 0)
    for who in ("reference", "Blood"):
        report.check(r[who]["getattr"] is not None and r[who]["getattr"]["max"] is None, f"{who} reports no latency for lost probes")


def scenario_refused(report, r):
    for who in ("reference", "Blood"):
        x = r[who]
        report.check(x["refused"] and x["status"] == 1, f"{who} probes nothing and ends with status {x['status']}, expected 1")
        report.check(x["null_calls"] == 0 and x["getattr_calls"] == 0, f"{who} sent {x['null_calls']} NULL and {x['getattr_calls']} GETATTR calls, expected none")
    report.same("what is said on standard error", r["reference"]["words"], r["Blood"]["words"])


def scenario_export_closes(report, r):
    # Five calls to a connection, NULL and GETATTR in turn.
    for who in ("reference", "Blood"):
        x = r[who]
        row = x["getattr"]
        report.check(x["status"] == 0 and (x["probes"], x["errors"]) == (50, 0) and row is not None and (row["probes"], row["errors"]) == (50, 0),
                     f"{who}: status {x['status']}, and every probe has its outcome")
        report.check(x["mount_calls"] == [MNT_PROCEDURE, UMNT_PROCEDURE], f"{who} fetched the handle once, and kept it when the connection was lost ({x['mount_calls']})")
        report.check(x["nfs_connections"] >= 2, f"{who} went on with another connection ({x['nfs_connections']} in all)")
        if row is not None:
            answered = x["probes"] - x["lost"] + row["probes"] - row["lost"]
            report.check(x["null_calls"] + x["getattr_calls"] == answered,
                         f"{who}: the server saw {x['null_calls'] + x['getattr_calls']} calls and {answered} probes were answered")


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
    ("closes after 5 calls", "the connection is opened again after 250 ms, and the slots between are lost and not made up for",
     ["--close-after-calls", "5"], ["--count", "50"], scenario_server_closes),
    ("has an export and answers GETATTR after 3 ms", "the handle is fetched once, and the GETATTR probes have their own timetable, half an interval later",
     ["--getattr-delay-us", "3000"], ["--count", "100", *WITH_EXPORT], scenario_export),
    ("says that the file handle is stale", "a status other than NFS3_OK is an error reply, and its reason is told once",
     ["--getattr-failure", "70"], ["--count", "30", *WITH_EXPORT], scenario_getattr_fails),
    ("answers GETATTR after the timeout", "only the GETATTR probes are lost",
     ["--getattr-delay-us", "300000"], ["--count", "30", "--timeout", "100", *WITH_EXPORT], scenario_getattr_lost),
    ("closes after 5 calls, with an export", "the handle outlives the connection",
     ["--close-after-calls", "5"], ["--count", "50", *WITH_EXPORT], scenario_export_closes),
    ("refuses the export", "a run that waiting cannot help is refused before it begins, with advice",
     ["--mount-refusal", "13"], ["--count", "30", *WITH_EXPORT], scenario_refused),
    ("has no such export", "the same with the other advice",
     ["--mount-refusal", "2"], ["--count", "30", *WITH_EXPORT], scenario_refused),
    ("has no MOUNT service on the port given", "a wrong --mount-port is told from a server that is down",
     [], ["--count", "30", "--export", "/export", "--mount-port", "1"], scenario_refused),
    ("is not there, and an export was asked for", "an endpoint that is out of reach starts as down, whatever else is missing",
     None, ["--count", "3", *WITH_EXPORT], scenario_closed_port),
]


def self_test():
    """Runs the timetable checks on made-up arrival times. True if each case was judged right."""
    count = 200

    def jitter(index):
        # Repeatable, between 0 and 0.06 ms: what a loopback connection adds.
        return ((index * 7919) % 61) / 1000

    def on_time():
        return [index * INTERVAL_MS + jitter(index) for index in range(count)]

    def with_late_sends():
        # One send in twenty is 2 to 9 ms late, and the timetable does not bend for it.
        return [at + (2 + index % 8 if index % 20 == 7 else 0) for index, at in enumerate(on_time())]

    def after_a_stall():
        # The client is held up for 100 ms: ten calls leave together, the rest on time.
        return [max(at, 600.0) if 500 <= at < 600 else at for at in on_time()]

    def drifting():
        # Every interval is 0.03 ms too long.
        return [index * (INTERVAL_MS + 0.03) + jitter(index) for index in range(count)]

    def waiting_for_replies():
        # The next call leaves an interval after the reply to the one before, which took 5 ms.
        return [index * (INTERVAL_MS + 5.0) + jitter(index) for index in range(count)]

    def slot_left_out(at_index):
        # One slot is skipped, and every call after it is an interval behind.
        return [at + (INTERVAL_MS if index >= at_index else 0) for index, at in enumerate(on_time())]

    def slot_made_up_later(at_index, after):
        # One slot is skipped, and `after` slots later two calls leave together: the totals and
        # the end of the run are as they should be.
        return [at + (INTERVAL_MS if at_index <= index < at_index + after else 0) for index, at in enumerate(on_time())]

    def interval_from_the_send_before():
        # Each call leaves an interval after the call before it was sent, so that every late
        # send moves all the later ones.
        arrivals, at = [], 0.0
        for index in range(count):
            arrivals.append(at + jitter(index))
            at += INTERVAL_MS + (5.0 if index % 20 == 7 else 0.0)
        return arrivals

    def one_send_early():
        return [at - (5.0 if index == 50 else 0.0) for index, at in enumerate(on_time())]

    def jump_ahead(at_index):
        # Two calls leave together, and every call after them is an interval ahead.
        return [at - (INTERVAL_MS if index >= at_index else 0) for index, at in enumerate(on_time())]

    # (name, arrivals, the ordinary checks must hold, the strict checks must hold)
    cases = [
        ("every call on time", on_time(), True, True),
        ("one send in twenty is late, the timetable holds", with_late_sends(), True, False),
        ("ten calls leave together after a stall of 100 ms", after_a_stall(), True, False),
        ("every interval is 0.03 ms too long", drifting(), False, False),
        ("the client waits for each reply", waiting_for_replies(), False, False),
        ("a slot is left out a third of the way through", slot_left_out(count // 3), False, False),
        ("a slot is left out a tenth of the way through", slot_left_out(count // 10), False, False),
        ("a slot is left out five calls before the end", slot_left_out(count - 5), False, False),
        ("a slot is left out four calls before the end", slot_left_out(count - 4), False, False),
        # The limit of the ordinary checks: only the strict ones see this. Three calls an
        # interval behind at the very end are what a client shows that was held up once.
        ("a slot is left out three calls before the end", slot_left_out(count - 3), True, False),
        # Among the ordinary checks only the check of single slots sees the next two: a few
        # late calls of two hundred are within what the shares allow.
        ("a slot is left out half way through and made up for ten slots later", slot_made_up_later(count // 2, 10), False, False),
        ("a slot is left out half way through and made up for four slots later", slot_made_up_later(count // 2, 4), False, False),
        # The same limit in the middle of a run.
        ("a slot is left out half way through and made up for three slots later", slot_made_up_later(count // 2, 3), True, False),
        ("the timetable jumps an interval ahead after ten calls", jump_ahead(10), False, False),
        ("each interval counts from the send before", interval_from_the_send_before(), False, False),
        ("one call is sent 5 ms early", one_send_early(), False, False),
        ("a call is missing", on_time()[:-1], False, False),
    ]
    right = True
    for name, arrivals, ordinary_holds, strict_holds in cases:
        ordinary, strict = timetable_verdicts(arrivals, count)
        got_ordinary = all(passed for passed, _ in ordinary)
        got_strict = all(passed for passed, _ in strict)
        judged_right = (got_ordinary, got_strict) == (ordinary_holds, strict_holds)
        right = right and judged_right

        def words(holds):
            return "hold" if holds else "fail"
        print(f"{'ok  ' if judged_right else 'WRONG'}  {name}: ordinary checks {words(got_ordinary)} (expected to {words(ordinary_holds)}),"
              f" strict checks {words(got_strict)} (expected to {words(strict_holds)})")
        for passed, text in ordinary + strict:
            if not passed:
                print(f"          not held: {text}")
    # What the whole comparison comes to, by the kinds of checks that failed.
    for name, mode, exact, timed, strict, wanted in [
        ("everything passed", "strict", True, True, True, 0),
        ("only a strict check failed", "strict", True, True, False, ONLY_TIMING),
        ("only a timing check failed", "strict", True, False, True, ONLY_TIMING),
        ("an exact check failed", "strict", False, True, True, 1),
        ("an exact and a strict check failed", "strict", False, True, False, 1),
        ("a strict check failed that does not count", "ordinary", True, True, False, 0),
        ("timing checks failed that do not count", "accounting", True, False, False, 0),
        ("an exact check failed where timing does not count", "accounting", False, True, True, 1),
    ]:
        report = Report(mode)
        with contextlib.redirect_stdout(io.StringIO()):
            report.check(exact, "made up")
            report.timed(timed, "made up")
            report.strict_check(strict, "made up", "Blood")
        right = right and report.status() == wanted
        print(f"{'ok  ' if report.status() == wanted else 'WRONG'}  {name} ({mode}): status {report.status()} (expected {wanted})")
    return right


def main():
    arguments = sys.argv[1:]
    if arguments == ["--self-test"]:
        return 0 if self_test() else 1
    runs = 1
    mode = "ordinary"
    while arguments[:1] in (["--runs"], ["--strict"], ["--accounting"]):
        if arguments[0] in ("--strict", "--accounting"):
            mode = arguments[0][2:]
            arguments = arguments[1:]
        else:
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

    report = Report(mode)
    for run in range(runs):
        if runs > 1:
            print(f"===== run {run + 1} of {runs} =====")
        for name, shows, server_arguments, client_arguments, check in SCENARIOS:
            print(f"\n  The server {name}: {shows}")
            results = {who: one_run(program, fakenfs, server_arguments, client_arguments) for who, program in programs.items()}
            for who, x in results.items():
                def f(v):
                    return "n/a" if v is None else f"{v:.3f}"
                if x["refused"]:
                    print(f"    {who:9} refused with status {x['status']}: {x['stderr'].strip()}")
                    continue
                if x["getattr"] is not None:
                    g = x["getattr"]
                    print(f"    {who:9} getattr: probes {g['probes']} lost {g['lost']} errors {g['errors']} late {g['late']}"
                          f" | ms: min {f(g['min'])} p50 {f(g['p50'])} max {f(g['max'])} | server: {x['getattr_calls']} GETATTR calls")
                print(f"    {who:9} probes {x['probes']} lost {x['lost']} errors {x['errors']} late {x['late']}"
                      f" | ms: min {f(x['min'])} p50 {f(x['p50'])} p90 {f(x['p90'])} p99 {f(x['p99'])} max {f(x['max'])}"
                      f" | server: {x['null_calls']} NULL calls, gap {f(x['gap_median'])} (off by p99 {f(x['gap_off_p99'])}, max {f(x['gap_off_max'])}), latest {f(x['late_max'])} behind, span {f(x['span'])}, {x['connections']} connections")
            check(report, results)

    counted = {"accounting": "the exact checks", "ordinary": "the exact checks and the timing checks", "strict": "every check"}[mode]
    print(f"\n{counted} counted: {report.checks} checks, {report.failures} failed"
          + (f", {report.timing_failures} of them timing checks" if report.failures else ""))
    for kind in ("timing", "strict"):
        if sum(report.notes[kind].values()):
            print(f"{kind} checks, run as notes: "
                  + "; ".join(f"{who}: {report.notes_not_held[kind][who]} of {report.notes[kind][who]} did not hold" for who in ("reference", "Blood", "both") if report.notes[kind][who]))
    return report.status()


if __name__ == "__main__":
    sys.exit(main())
