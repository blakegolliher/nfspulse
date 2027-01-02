#!/usr/bin/env python3
"""Compares the JSON lines of the Blood build with those of the Rust reference.

Both programs run at the same time against the reference's own fake NFS servers on loopback
(harness/src/bin/fakefarm.rs), each against servers of its own, so that neither sees the other's
load on a connection.

    scripts/compare-json.py [--only NAME] [REFERENCE [BLOOD [FAKEFARM]]]

Exit status 0 if every check passed, 1 if one failed.

Compared exactly, for every line of a run:

  * the bytes of the line but for its numbers: the same keys in the same order with the same
    punctuation, `null` in the same places, the same target and address;
  * `second`, and what became of the probes of that second: answered, lost and error replies of each
    kind at each endpoint. The behaviours are chosen so that these do not depend on the time a reply
    takes;
  * that the latencies are in order (`min_ns` <= `median_ns` <= `max_ns`), that the layers are
    those that follow from the medians of the same line, and that `timestamp_ms` goes up by 1,000;
  * the exit status and standard error.

Then the ways such a run ends: by --count, by a signal, by a reader that goes away, and by a disk
that is full.
"""

import json
import os
import re
import signal
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KINDS = ("handshake", "null", "getattr")


class Report:
    def __init__(self):
        self.passed = self.failed = 0

    def check(self, condition, what):
        if condition:
            self.passed += 1
        else:
            self.failed += 1
            print(f"  FAILED  {what}")


def start_farm(fakefarm, port, arguments):
    process = subprocess.Popen([fakefarm, "--port", str(port), *arguments], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    process.stdout.readline()
    return process


def stop_farm(process):
    process.stdin.close()
    process.wait(timeout=10)


def skeleton(line):
    """The line with every number replaced. `null` stays, and so does what is in quotes."""
    parts = re.split(r'("(?:[^"\\]|\\.)*")', line)
    return "".join(part if part.startswith('"') else re.sub(r"\d+", "0", part) for part in parts)


def counts(line):
    return [[(kind, one[kind]["answered"], one[kind]["lost"], one[kind]["error_replies"]) for kind in KINDS if kind in one] for one in line["endpoints"]]


def layers_from(handshake, null, getattr):
    """The layers that follow from the medians of one line.

    The upper edge of a layer is the median of its probe, and never above the edge of a deeper
    probe: a shallow probe can have the higher median by chance, and no layer is negative. A layer
    that rests on a probe without a median is None.
    """
    def lower(*edges):
        known = [edge for edge in edges if edge is not None]
        return min(known) if known else None

    rpc_top = None if null is None else lower(null, getattr)
    network_top = None if handshake is None else lower(handshake, rpc_top, getattr)
    between = lambda bottom, top: None if bottom is None or top is None else top - bottom
    return network_top, between(network_top, rpc_top), between(rpc_top, getattr)


def check_figures(report, who, lines):
    for before, after in zip(lines, lines[1:]):
        report.check(after["second"] == before["second"] + 1, f"{who}: second {after['second']} after {before['second']}")
        report.check(after["timestamp_ms"] == before["timestamp_ms"] + 1000, f"{who}: timestamps {before['timestamp_ms']} and {after['timestamp_ms']}")
    for line in lines:
        for one in line["endpoints"]:
            where = f"{who}, second {line['second']}, {one['address']}"
            for kind in KINDS:
                if kind not in one:
                    continue
                low, middle, high = (one[kind][key] for key in ("min_ns", "median_ns", "max_ns"))
                if one[kind]["answered"] == 0:
                    report.check(low is None and middle is None and high is None, f"{where}: a latency without an answer")
                else:
                    report.check(0 < low <= middle <= high, f"{where}: {low}, {middle}, {high} are not in order")
            medians = [one[kind]["median_ns"] if kind in one else None for kind in KINDS]
            # The metadata layer is there exactly when GETATTR is probed.
            report.check(("metadata_ns" in one["layers"]) == ("getattr" in one), f"{where}: the layers are {one['layers']}")
            told = tuple(one["layers"].get(key) for key in ("network_ns", "rpc_ns", "metadata_ns"))
            report.check(told == layers_from(*medians), f"{where}: the layers are {told}, and {layers_from(*medians)} follows from the medians {medians}")


def run_both(programs, fakefarm, farm_arguments, arguments, port):
    """Runs both at the same time, and returns (status, lines of text, standard error) of each."""
    farms, processes = [], []
    try:
        for number, program in enumerate(programs):
            farms.append(start_farm(fakefarm, port + number, farm_arguments))
            given = [str(port + number) if word == "PORT" else word for word in arguments]
            processes.append(subprocess.Popen([program, "--port", str(port + number), *given], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True))
        ended = []
        for process in processes:
            out, err = process.communicate(timeout=60)
            ended.append((process.returncode, out.splitlines(), err))
        return ended
    finally:
        for process in processes:
            if process.poll() is None:
                process.kill()
                process.wait()
        for farm in farms:
            stop_farm(farm)


EXPORT = ["--export", "/export", "--mount-port", "PORT"]
# Name, the servers, the program's arguments, and the least number of lines.
RUNS = [
    ("two healthy endpoints", ["--healthy", "2"], ["--count", "300", "--interval", "10", "127.0.0.1", "127.0.0.2"], 3),
    ("a count that ends within a second", ["--healthy", "1"], ["--count", "25", "--interval", "50", "127.0.0.1"], 2),
    ("the longest interval", ["--healthy", "1"], ["--count", "3", "--interval", "1000", "127.0.0.1"], 3),
    ("a healthy and a silent endpoint", ["--healthy", "1", "--silent", "1"], ["--count", "60", "--interval", "50", "--timeout", "300", "127.0.0.1", "127.0.0.2"], 3),
    ("nothing listens at the second endpoint", ["--healthy", "1"], ["--count", "60", "--interval", "50", "--timeout", "300", "127.0.0.1", "127.0.0.9"], 3),
    ("with an export", ["--healthy", "2", "--getattr-delay-us", "700"], [*EXPORT, "--count", "150", "--interval", "20", "127.0.0.1", "127.0.0.2"], 3),
    ("a name as the target", ["--healthy", "1"], ["--count", "40", "--interval", "50", "localhost"], 2),
]


def compare_runs(report, programs, fakefarm, only):
    port = 21600
    for name, farm_arguments, arguments, least in RUNS:
        port += 2
        if only not in name:
            continue
        print(name)
        reference, blood = run_both(programs, fakefarm, farm_arguments, ["--json", *arguments], port)
        report.check(reference[0] == blood[0] == 0, f"exit statuses {reference[0]} and {blood[0]}")
        report.check(len(blood[1]) == len(reference[1]) >= least, f"{len(reference[1])} lines from the reference and {len(blood[1])} from Blood")
        for theirs, ours in zip(reference[1], blood[1]):
            report.check(skeleton(theirs) == skeleton(ours), f"the lines differ\n    reference {theirs}\n    blood     {ours}")
            theirs, ours = json.loads(theirs), json.loads(ours)
            report.check(counts(theirs) == counts(ours), f"second {ours['second']}: the reference counted {counts(theirs)} and Blood {counts(ours)}")
        check_figures(report, "blood", [json.loads(line) for line in blood[1]])
        check_figures(report, "reference", [json.loads(line) for line in reference[1]])


def endings(report, programs, fakefarm):
    print("the ways to end")
    farm = start_farm(fakefarm, 21590, ["--healthy", "1"])
    try:
        arguments = ["--port", "21590", "--json", "--interval", "50", "127.0.0.1"]
        seen = {}
        for who, program in zip(("reference", "blood"), programs):
            for name, number in (("SIGINT", signal.SIGINT), ("SIGTERM", signal.SIGTERM)):
                process = subprocess.Popen([program, *arguments], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                time.sleep(2.6)
                process.send_signal(number)
                out, err = process.communicate(timeout=10)
                seen[who, name] = (process.returncode, len(out.splitlines()), err)
            # A reader that goes away after two lines.
            process = subprocess.Popen([program, *arguments], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            first = [process.stdout.readline() for _ in range(2)]
            process.stdout.close()
            began = time.monotonic()
            status = process.wait(timeout=10)
            seen[who, "a reader that leaves"] = (status, len(first), process.stderr.read())
            report.check(time.monotonic() - began < 3, f"{who}: {time.monotonic() - began:.1f} s from the reader's end to the program's")
            process.stderr.close()
            # A full disk.
            with open("/dev/full", "w") as full:
                ended = subprocess.run([program, *arguments], stdout=full, stderr=subprocess.PIPE, text=True, timeout=10)
            # The reference adds the number of the error.
            seen[who, "a full disk"] = (ended.returncode, 0, re.sub(r" \(os error \d+\)", "", ended.stderr))
        for name in ("SIGINT", "SIGTERM", "a reader that leaves", "a full disk"):
            report.check(seen["reference", name] == seen["blood", name], f"{name}: the reference ended with {seen['reference', name]} and Blood with {seen['blood', name]}")
    finally:
        stop_farm(farm)


def main():
    arguments = sys.argv[1:]
    only = ""
    if arguments[:1] == ["--only"]:
        only, arguments = arguments[1], arguments[2:]
    given = dict(enumerate(arguments))
    reference = given.get(0, os.path.join(os.path.dirname(os.path.dirname(HERE)), "target", "release", "nfspulse"))
    blood = given.get(1, os.path.join(HERE, "build", "nfspulse"))
    fakefarm = given.get(2, os.path.join(HERE, "harness", "target", "release", "fakefarm"))
    report = Report()
    compare_runs(report, (reference, blood), fakefarm, only)
    if only in "the ways to end":
        endings(report, (reference, blood), fakefarm)
    print(f"{report.passed} checks passed, {report.failed} failed")
    return 1 if report.failed else 0


if __name__ == "__main__":
    sys.exit(main())
