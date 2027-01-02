#!/usr/bin/env python3
"""Runs the Blood build without --count for a long time and watches what it holds.

A run without end must not keep anything that grows with the run. This starts the reference's
fake NFS servers on loopback (harness/src/bin/fakefarm.rs), some of each kind, points
build/nfspulse-bench at them and at some addresses where nothing listens, lets it probe for
the time given, and stops it with SIGINT. While it runs, every ten seconds:

  * its resident memory, its open files and its threads are read from /proc;
  * its processor time so far is read;
  * the servers are asked for the calls that arrived since the last time.

    scripts/soak.py [--minutes N] [--healthy N] [--delayed N] [--silent N] [--closing N]
                    [--unreachable N] [--interval MS] [--timeout MS] [--json FILE] [--export]
                    [--lines | --live]

The defaults are an hour, 100 healthy endpoints and 10 of each other kind, and the program's
own default interval and timeout (100 ms and 2 s): 1,400 probes a second, of which 100 a
second stay unanswered until their timeout and 100 a second have no connection.

With --export the program probes the servers' export as well. Each endpoint then fetches a file
handle and sends a GETATTR call for every NULL call. A silent server hands out no handle, so its
endpoint never has a connection to probe on.

With --lines the program runs with its own option --json: it writes a line for each second and no
summary. The probes of every endpoint are then added up from the lines, and no second may be
missing between the first line and the last. A line waits for the last outcome of its second, so
the seconds within the timeout before the end have none.

With --live the program draws its display, on a terminal that this script makes and whose output it
takes as fast as it comes. The summary follows the display on the same terminal.

Exit status 0 if every check passed, 1 if not. The checks:

  * The program ends within a second of SIGINT with its summary, if it has one, and status 0.
  * Every healthy and delayed endpoint has a probe for every interval of the run in its
    summary, none of them lost, and its server saw each of them: in every window of ten
    seconds the number of calls that the window has room for, give or take one.
  * Memory does not grow with the run, in two parts that are checked apart.
    The statistics may grow up to a ceiling and no further: a histogram gets a piece of 8 KiB
    the first time a latency falls into a range that had none before, which a rare slow reply
    does long into a run, and there are at most 22 such ranges up to a timeout of 2 s. The
    program reports what they take at the end, and that must be within the ceiling.
    Everything else must not grow with time. It is what is left of the resident memory when
    the statistics are taken off, and it is compared with the same figure of a run of one
    minute with the same settings, which is made first. The long run may have half a mebibyte
    more, and what its fullest turn explains: the vector that takes a turn's events keeps the
    size it once needed, and the turn after a stall of some seconds reports thousands where an
    ordinary one reports a few. That follows from the longest time the machine did not run the
    program, and not from the length of the run. The program reports the most events of one
    turn, and the allowance is worked out from that (`events_allowance_kb`).
    One thing is left out of both figures and reported beside them: huge pages outside the
    heap. Where the kernel is set to use them, it backs the stack of a thread with one page
    of 2 MiB or with small pages depending on the address the stack happens to get, so two
    runs of the same length differ by 2 MiB for no reason that lies in the program.
  * Open files never exceed what is counted before a run (two for each endpoint, three with an
    export, and 16 more), and the most in the second half of the run is no more than in the first.
  * The number of threads is three from the first reading to the last: the probing thread
    and the writers of the two output streams. With --live it is the same number throughout,
    whatever it is.
  * The reactor counted no wait that came back early and no turn without progress beyond a
    few in a row.

The figures are written to the JSON file, if one is given, with every reading.
"""

import fcntl
import json
import os
import random
import signal
import statistics
import struct
import subprocess
import sys
import termios
import threading
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BENCH = os.path.join(HERE, "build", "nfspulse-bench")
FAKEFARM = os.path.join(HERE, "harness", "target", "release", "fakefarm")
EVERY_SECONDS = 10
OTHER_DESCRIPTORS = 16
# What the memory beside the statistics may be above that of the run of one minute.
SLACK_KB = 512
BASELINE_SECONDS = 60
# A histogram's pieces: 1024 counts of 8 bytes, one piece for every doubling of the latency
# above 2048 ns and two for everything below (src/histogram.blood).
PIECE_BYTES = 8192
# The pieces of the histogram of the client's own latenesses, which reaches to 60 s.
LATENESS_PIECES = 27
# One entry of the vector that takes a turn's events (src/endpoint.blood, `Event`).
EVENT_BYTES = 88
TICK = os.sysconf("SC_CLK_TCK")


def address_of(number):
    return f"127.0.{number // 254}.{number % 254 + 1}"


def start_farm(options):
    for _ in range(20):
        port = random.randint(20000, 39999)
        arguments = [FAKEFARM, "--port", str(port), "--healthy", str(options["healthy"]), "--delayed", str(options["delayed"]),
                     "--delay-us", "2000", "--silent", str(options["silent"]), "--closing", str(options["closing"]), "--close-after-calls", "5"]
        farm = subprocess.Popen(arguments, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        line = farm.stdout.readline()
        if line.startswith("{"):
            return farm, json.loads(line)["port"]
        farm.kill()
        farm.wait()
    raise RuntimeError("no port was free for the servers in twenty tries")


def calls_of(farm):
    """How many calls each server saw since the last time, and its connections."""
    farm.stdin.write("calls\n")
    farm.stdin.flush()
    servers = []
    while True:
        record = json.loads(farm.stdout.readline())
        if record.get("end") == "calls":
            return servers
        servers.append({"kind": record["kind"], "calls": len(record["at_us"]), "getattr_calls": len(record["getattr_at_us"]), "connections": record["connections"]})


def reading_of(pid):
    status = {}
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            name, _, value = line.partition(":")
            status[name] = value.split()[0] if value.split() else ""
    with open(f"/proc/{pid}/stat") as f:
        text = f.read()
    fields = text[text.rindex(")") + 2:].split()
    return {
        "rss_kb": int(status["VmRSS"]), "peak_rss_kb": int(status["VmHWM"]), "threads": int(status["Threads"]),
        "open_files": len(os.listdir(f"/proc/{pid}/fd")), "cpu_s": (int(fields[11]) + int(fields[12])) / TICK,
    }


def statistics_ceiling(endpoints, timeout_ms, with_export):
    """The most bytes that the histograms of a run can take: two for each endpoint, a third with
    an export, and one for the run of how late the client was. The two tables of each histogram, which name and count
    its pieces, are 32 bytes for a piece."""
    pieces, outside = 2, 2048
    while outside <= timeout_ms * 1_000_000:
        outside *= 2
        pieces += 1
    return ((3 if with_export else 2) * endpoints * pieces + LATENESS_PIECES) * (PIECE_BYTES + 32)


def events_allowance_kb(short_most, long_most):
    """What the vector of a turn's events may take in the long run beyond the short one. It
    doubles when it is full: the events themselves, and the smaller vectors it had before,
    which are free again and may still be resident. Those add up to less than its capacity,
    which is at most twice the events."""
    return 3 * EVENT_BYTES * max(0, long_most - short_most) / 1024


def figures_in(path):
    with open(path) as f:
        for line in f:
            if line.startswith("nfspulse-bench: "):
                return json.loads(line[len("nfspulse-bench: "):])
    return None


class Output:
    """Where the program's standard output goes: a file, or a terminal that is read all the time."""

    def __init__(self, options, path):
        self.path, self.live = path, options["live"]
        self.file = open(path, "wb")
        self.taken = 0
        self.reader = None
        self.terminal = None

    def start(self, command, err):
        if not self.live:
            return subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=self.file, stderr=err)
        ours, its = os.openpty()
        fcntl.ioctl(its, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 160, 0, 0))
        environment = {**os.environ, "TERM": "xterm-256color"}
        environment.pop("NO_COLOR", None)
        program = subprocess.Popen(command, stdin=its, stdout=its, stderr=err, env=environment, start_new_session=True)
        os.close(its)
        self.terminal = ours
        self.reader = threading.Thread(target=self.take, daemon=True)
        self.reader.start()
        return program

    def take(self):
        """Keeps what comes after the display: everything since the alternate screen was left."""
        kept = b""
        while True:
            try:
                piece = os.read(self.terminal, 65536)
            except OSError:  # The other end is closed.
                piece = b""
            if not piece:
                break
            self.taken += len(piece)
            kept += piece
            left = kept.rfind(b"\x1b[?1049l")
            # A longer tail than the sequence, as it can arrive in two pieces.
            kept = kept[left:] if left >= 0 else kept[-16:]
        self.file.write(kept.replace(b"\r\n", b"\n"))

    def close(self):
        if self.reader is not None:
            self.reader.join(timeout=10)
            os.close(self.terminal)
        self.file.close()


def other_memory_of_a_short_run(options, endpoints, scratch):
    """Resident memory beside the statistics, in kB, at the end of a run of one minute, and the
    most events that one of its turns reported."""
    farm, port = start_farm(options)
    err_path = os.path.join(scratch, "short-notes.txt")
    try:
        output = Output(options, os.path.join(scratch, "short-summary.txt"))
        with open(err_path, "w") as err:
            program = output.start(command_for(options, port, endpoints), err)
        time.sleep(BASELINE_SECONDS)
        rss_kb = reading_of(program.pid)["rss_kb"] - huge_pages_kb(program.pid)[0]
        program.send_signal(signal.SIGINT)
        program.wait(timeout=10)
        output.close()
    finally:
        farm.stdin.close()
        farm.wait(timeout=10)
    figures = figures_in(err_path)
    return rss_kb - figures["statistics_bytes"] / 1024, figures["most_reported"]


def command_for(options, port, endpoints):
    return ([BENCH, "--port", str(port), "--interval", str(options["interval"]), "--timeout", str(options["timeout"])]
            + (["--export", "/export", "--mount-port", str(port)] if options["export"] else [])
            + (["--json"] if options["lines"] else [])
            + [address_of(number) for number in range(endpoints)])


def huge_pages_kb(pid):
    """Huge pages in the mappings that are not the heap, which are the stacks of threads, and in the
    heap."""
    outside, inside, in_heap = 0, 0, False
    with open(f"/proc/{pid}/smaps") as f:
        for line in f:
            words = line.split()
            if "-" in words[0] and not words[0].endswith(":"):
                in_heap = words[-1] == "[heap]"
            elif words[0] == "AnonHugePages:":
                if in_heap:
                    inside += int(words[1])
                else:
                    outside += int(words[1])
    return outside, inside


def rows_of(summary):
    """[{"label": ..., "handshake": {...}, "null": {...}}] in the order of the tables."""
    tables = []
    lines = summary.splitlines()
    for at, line in enumerate(lines):
        if at + 1 < len(lines) and lines[at + 1].startswith("  probe ") and line and not line.startswith(" "):
            tables.append({"label": line})
            continue
        words = line.split()
        if tables and len(words) >= 5 and words[0] in ("handshake", "null", "getattr"):
            tables[-1][words[0]] = {"probes": int(words[1]), "lost": int(words[2]), "errors": int(words[3]), "late": int(words[4])}
    return tables


def rows_of_lines(text, failures):
    """The same from the lines of --json, added up over their seconds, and the last second."""
    tables, last = [], None
    for text_line in text.splitlines():
        try:
            line = json.loads(text_line)
        except ValueError:
            failures.append(f"a line that is no JSON after second {last}: {text_line[:80]!r}")
            break
        if line["second"] != (0 if last is None else last + 1):
            failures.append(f"the line of second {line['second']} follows that of second {last}")
        last = line["second"]
        if not tables:
            tables = [{"label": endpoint["address"]} for endpoint in line["endpoints"]]
        for table, endpoint in zip(tables, line["endpoints"]):
            for kind in ("handshake", "null", "getattr"):
                if kind in endpoint:
                    of_kind = endpoint[kind]
                    row = table.setdefault(kind, {"probes": 0, "lost": 0, "errors": 0})
                    row["lost"] += of_kind["lost"]
                    row["errors"] += of_kind["error_replies"]
                    row["probes"] += of_kind["answered"] + of_kind["lost"] + of_kind["error_replies"]
    return tables, last


def main():
    options = {"minutes": 60.0, "healthy": 100, "delayed": 10, "silent": 10, "closing": 10, "unreachable": 10, "interval": 100, "timeout": 2000, "export": False, "lines": False, "live": False}
    json_path = None
    arguments = sys.argv[1:]
    while arguments:
        name = arguments.pop(0)
        if name == "--json":
            json_path = arguments.pop(0)
        elif name in ("--export", "--lines", "--live"):
            options[name[2:]] = True
        elif name.startswith("--") and name[2:] in options:
            options[name[2:]] = float(arguments.pop(0)) if name == "--minutes" else int(arguments.pop(0))
        else:
            print(f"unknown argument {name}", file=sys.stderr)
            return 2
    if options["lines"] and options["live"]:
        print("--lines and --live do not go together", file=sys.stderr)
        return 2
    for needed in (BENCH, FAKEFARM):
        if not os.path.exists(needed):
            print(f"{needed} is missing: run scripts/build.sh and scripts/build-reference.sh first", file=sys.stderr)
            return 2
    kinds = (["healthy"] * options["healthy"] + ["delayed"] * options["delayed"] + ["silent"] * options["silent"]
             + ["closing"] * options["closing"] + ["unreachable"] * options["unreachable"])
    endpoints = len(kinds)
    seconds = options["minutes"] * 60
    scratch = os.path.join(HERE, "build", "soak")
    os.makedirs(scratch, exist_ok=True)
    out_path, err_path = os.path.join(scratch, "summary.txt"), os.path.join(scratch, "notes.txt")

    short_other_kb, short_most = other_memory_of_a_short_run(options, endpoints, scratch)
    print(f"a run of {BASELINE_SECONDS} s with these settings has {short_other_kb:.0f} kB of resident memory beside its statistics", flush=True)
    farm, port = start_farm(options)
    failures = []
    final_rss_kb = final_huge_kb = final_heap_huge_kb = None
    try:
        command = command_for(options, port, endpoints)
        output = Output(options, out_path)
        with open(err_path, "w") as err:
            program = output.start(command, err)
        began = time.monotonic()
        print(f"{endpoints} endpoints ({options['healthy']} healthy, {options['delayed']} delayed, {options['silent']} silent, {options['closing']} closing,"
              f" {options['unreachable']} unreachable), a probe every {options['interval']} ms, timeout {options['timeout']} ms, {'with' if options['export'] else 'without'} an export{', as JSON lines' if options['lines'] else ', with the display' if options['live'] else ''}, for {options['minutes']:g} minutes;"
              f" process {program.pid}", flush=True)
        readings = []
        calls_of(farm)
        window_began = time.monotonic()
        next_at = began + EVERY_SECONDS
        shown_at = 0
        while True:
            now = time.monotonic()
            if now - began >= seconds:
                break
            time.sleep(max(0.0, min(next_at, began + seconds) - now))
            if program.poll() is not None:
                failures.append(f"the program ended by itself after {time.monotonic() - began:.0f} s with status {program.returncode}")
                break
            if time.monotonic() < next_at:
                continue
            next_at += EVERY_SECONDS
            reading = reading_of(program.pid)
            servers = calls_of(farm)
            took = time.monotonic() - window_began
            window_began = time.monotonic()
            reading.update({"at_s": time.monotonic() - began, "window_s": took, "calls": [server["calls"] for server in servers], "getattr_calls": [server["getattr_calls"] for server in servers]})
            readings.append(reading)
            if reading["at_s"] - shown_at >= 300 or len(readings) == 1:
                shown_at = reading["at_s"]
                print(f"  {reading['at_s'] / 60:6.1f} min: rss {reading['rss_kb']} kB (most {reading['peak_rss_kb']}), {reading['open_files']} files, {reading['threads']} threads,"
                      f" cpu {reading['cpu_s']:.1f} s, {sum(reading['calls'])} calls in the last {took:.1f} s", flush=True)
        ran = time.monotonic() - began
        status = None
        if program.poll() is None:
            final_rss_kb, (final_huge_kb, final_heap_huge_kb) = reading_of(program.pid)["rss_kb"], huge_pages_kb(program.pid)
            told = time.monotonic()
            program.send_signal(signal.SIGINT)
            try:
                status = program.wait(timeout=10)
            except subprocess.TimeoutExpired:
                program.kill()
                program.wait()
                failures.append("the program had not ended ten seconds after SIGINT")
            ended_in = time.monotonic() - told
            if status is not None:
                if status != 0:
                    failures.append(f"exit status {status} after SIGINT")
                if ended_in > 1.0:
                    failures.append(f"the program took {ended_in:.2f} s to end after SIGINT")
        last = calls_of(farm)
        output.close()
    finally:
        try:
            farm.stdin.close()
            farm.wait(timeout=10)
        except (OSError, subprocess.TimeoutExpired):
            farm.kill()

    with open(out_path) as f:
        written = f.read()
    last_second = None
    if options["lines"]:
        tables, last_second = rows_of_lines(written, failures)
    else:
        tables = rows_of(written)
    with open(err_path) as f:
        said = f.read().splitlines()
    figures = figures_in(err_path)
    notes = sum(1 for line in said if not line.startswith("nfspulse-bench: "))

    # --- the summary against the run ---
    if len(tables) != endpoints:
        failures.append(f"the summary has {len(tables)} tables for {endpoints} endpoints")
    else:
        expected = ran * 1000 / options["interval"]
        # With an export and an endpoint that gives no answer, the run begins once the time for
        # fetching its handle is over.
        waits_for_handle = options["export"] and options["silent"] + options["unreachable"] > 0
        allowed_missing = 4 + (options["timeout"] / options["interval"] if waits_for_handle else 0)
        if options["lines"]:
            # The seconds whose last outcome had not come when the run was stopped have no line.
            unwritten = 2 + options["timeout"] / 1000
            allowed_missing += unwritten * 1000 / options["interval"]
            if last_second is None or last_second < ran - 1 - unwritten - (options["timeout"] / 1000 if waits_for_handle else 0):
                failures.append(f"the last line is of second {last_second} in a run of {ran:.1f} s")
        for number, (kind, table) in enumerate(zip(kinds, tables)):
            for name in ("null", "getattr") if options["export"] else ("null",):
                row = table.get(name)
                if row is None:
                    failures.append(f"endpoint {number} ({kind}): no {name} row")
                    continue
                if kind in ("healthy", "delayed"):
                    # The run is stopped at some moment of the last interval, and starts 50 ms
                    # after the connections are made.
                    if not expected - allowed_missing <= row["probes"] <= expected + 1:
                        failures.append(f"endpoint {number} ({kind}): {row['probes']} {name} probes in {ran:.1f} s of a probe every {options['interval']} ms")
                    if row["lost"] or row["errors"]:
                        failures.append(f"endpoint {number} ({kind}): {row['lost']} {name} probes lost and {row['errors']} refused by a server that answers every call")
                if kind in ("silent", "unreachable") and row["lost"] != row["probes"]:
                    failures.append(f"endpoint {number} ({kind}): {row['probes'] - row['lost']} {name} probes not lost, where none can be answered")
            shaken = table.get("handshake")
            if shaken is None or abs(shaken["probes"] - ran) > 3 + (unwritten + options["timeout"] / 1000 if options["lines"] else 0):
                failures.append(f"endpoint {number} ({kind}): handshakes {shaken} in {ran:.1f} s of one a second")

    # --- the servers' windows ---
    uneven = 0
    for reading in readings:
        room = reading["window_s"] * 1000 / options["interval"]
        if reading is readings[0] and options["export"]:
            continue  # The first window holds the fetching of the handles.
        answering = ("healthy", "delayed") if options["export"] else ("healthy", "delayed", "silent")
        counted = [("calls", number) for number in range(len(reading["calls"]))]
        if options["export"]:
            counted += [("getattr_calls", number) for number in range(len(reading["calls"]))]
        for name, number in counted:
            kind = kinds[number]
            if kind in answering and abs(reading[name][number] - room) > 2.5:
                uneven += 1
                if uneven <= 5:
                    failures.append(f"endpoint {number} ({kind}): {reading[name][number]} {name} in the {reading['window_s']:.2f} s before {reading['at_s']:.0f} s, which have room for {room:.1f}")
    if uneven > 5:
        failures.append(f"and {uneven - 5} more windows with too few or too many calls")

    # --- what the program held ---
    report = {"options": options, "endpoints": endpoints, "ran_s": ran, "status": status, "notes": notes, "figures": figures,
              "last_second": last_second, "bytes_drawn": output.taken if options["live"] else None}
    if len(readings) >= 10:
        tenth = max(1, len(readings) // 10)
        early = statistics.median(reading["rss_kb"] for reading in readings[tenth:2 * tenth])
        late = statistics.median(reading["rss_kb"] for reading in readings[-tenth:])
        report.update({"rss_early_kb": early, "rss_late_kb": late, "rss_growth_kb": late - early,
                       "rss_peak_kb": max(reading["peak_rss_kb"] for reading in readings)})
        half = len(readings) // 2
        descriptors = (3 if options["export"] else 2) * endpoints + OTHER_DESCRIPTORS
        files_first, files_second = max(r["open_files"] for r in readings[:half]), max(r["open_files"] for r in readings[half:])
        report.update({"open_files_first_half": files_first, "open_files_second_half": files_second, "open_files_allowed": descriptors})
        if max(files_first, files_second) > descriptors:
            failures.append(f"{max(files_first, files_second)} files open, above the {descriptors} that are counted before a run")
        if files_second > files_first:
            failures.append(f"the most files open went from {files_first} in the first half of the run to {files_second} in the second")
        threads = sorted(set(reading["threads"] for reading in readings))
        report["threads"] = threads
        if options["live"] and len(threads) != 1:
            failures.append(f"the number of threads was {threads}, and one number is expected throughout")
        if not options["live"] and threads != [3]:
            failures.append(f"the number of threads was {threads}, and three are expected throughout")
        cpu = [(b["cpu_s"] - a["cpu_s"]) / (b["at_s"] - a["at_s"]) for a, b in zip(readings, readings[1:])]
        report.update({"cpu_share_median": statistics.median(cpu), "cpu_share_most": max(cpu), "cpu_s": readings[-1]["cpu_s"]})
    else:
        failures.append(f"only {len(readings)} readings: the run was too short to say anything about what it held")
    if figures is None:
        failures.append("the program did not report its figures at the end")
    else:
        ceiling = statistics_ceiling(endpoints, options["timeout"], options["export"])
        report.update({"statistics_bytes": figures["statistics_bytes"], "statistics_ceiling_bytes": ceiling, "short_run_other_kb": short_other_kb})
        if figures["statistics_bytes"] > ceiling:
            failures.append(f"the statistics take {figures['statistics_bytes']} bytes, above their ceiling of {ceiling}")
        if final_rss_kb is not None:
            other_kb = final_rss_kb - final_huge_kb - figures["statistics_bytes"] / 1024
            allowed_kb = SLACK_KB + events_allowance_kb(short_most, figures["most_reported"])
            report.update({"final_rss_kb": final_rss_kb, "final_huge_outside_heap_kb": final_huge_kb, "final_huge_in_heap_kb": final_heap_huge_kb, "other_kb": other_kb,
                           "short_run_most_reported": short_most, "most_reported": figures["most_reported"], "other_allowed_growth_kb": allowed_kb})
            if other_kb > short_other_kb + allowed_kb:
                failures.append(f"beside its statistics the program had {other_kb:.0f} kB of resident memory at the end, where a run of {BASELINE_SECONDS} s had {short_other_kb:.0f} kB,"
                                f" and {allowed_kb:.0f} kB more are allowed for a fullest turn of {figures['most_reported']} events against {short_most}")
        if figures["waits_early"] != 0:
            failures.append(f"{figures['waits_early']} waits came back early with nothing to report")
        if figures["most_idle_turns"] > 8:
            failures.append(f"{figures['most_idle_turns']} turns in a row without progress")
        if figures["stop"] != "signal":
            failures.append(f"the run stopped for the reason '{figures['stop']}', and not because of the signal")
    report["failures"] = failures
    report["readings"] = readings
    if json_path:
        with open(json_path, "w") as f:
            json.dump(report, f, indent=1)

    print(f"ran {ran / 60:.1f} minutes; exit status {status}; {notes} notes on standard error")
    if options["lines"]:
        print(f"lines: one for each second from 0 to {last_second}")
    if options["live"]:
        print(f"display: {output.taken} bytes drawn, {output.taken / ran:.0f} a second")
    if "rss_early_kb" in report:
        print(f"resident memory: {report['rss_early_kb']:.0f} kB in the second tenth of the run, {report['rss_late_kb']:.0f} kB in the last tenth"
              f" ({report['rss_growth_kb']:+.0f} kB), {report['rss_peak_kb']} kB at most")
        print(f"open files: at most {report['open_files_first_half']} in the first half, {report['open_files_second_half']} in the second; {report['open_files_allowed']} counted before a run")
        print(f"threads: {report['threads']}; processor: {100 * report['cpu_share_median']:.1f} % of one in the middle window, {100 * report['cpu_share_most']:.1f} % in the busiest, {report['cpu_s']:.1f} s in all")
    if "other_kb" in report:
        print(f"at the end: statistics {report['statistics_bytes'] / 1024:.0f} kB of a ceiling of {report['statistics_ceiling_bytes'] / 1024:.0f} kB; everything else {report['other_kb']:.0f} kB,"
              f" and {short_other_kb:.0f} kB in the run of {BASELINE_SECONDS} s ({report['other_kb'] - short_other_kb:+.0f} kB; {report['other_allowed_growth_kb']:.0f} kB allowed, with at most {report['most_reported']} events in a turn against {short_most});"
              f" huge pages outside the heap {report['final_huge_outside_heap_kb']} kB, and in the heap, where they count, {report['final_huge_in_heap_kb']} kB")
    if figures:
        endpoints_figures = figures["endpoints"]
        sent = sum(endpoint["sent"] for endpoint in endpoints_figures)
        print(f"reactor: {figures['turns']} turns, {figures['waits']} waits ({figures['waits_interrupted']} interrupted, {figures['waits_early']} early), {figures['events']} events"
              f" ({figures['stale_events']} stale), at most {figures['most_idle_turns']} idle turns in a row; {sent} requests written,"
              f" {sum(endpoint['connections'] for endpoint in endpoints_figures)} connections made, {sum(endpoint['lost_links'] for endpoint in endpoints_figures)} lost,"
              f" {sum(endpoint['failed_attempts'] for endpoint in endpoints_figures)} attempts failed, {sum(endpoint['stale_slots'] for endpoint in endpoints_figures)} slots too far behind to send")
        print(f"         requests written behind their slots: p50 {figures['behind_p50_ns'] / 1e6:.3f} ms, p99 {figures['behind_p99_ns'] / 1e6:.3f} ms, p99.9 {figures['behind_p999_ns'] / 1e6:.3f} ms, most {max(endpoint['behind_most_ns'] for endpoint in endpoints_figures) / 1e6:.3f} ms")
        print(f"         statistics {figures['statistics_bytes']} bytes at the end; most calls in flight at one endpoint {max(endpoint['most_in_flight'] for endpoint in endpoints_figures)},"
              f" in {max(endpoint['most_seats'] for endpoint in endpoints_figures)} seats; {figures['heap_allocations']} allocations in the run")
    for failure in failures:
        print(f"FAILED: {failure}")
    print("every check passed" if not failures else f"{len(failures)} check(s) FAILED")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
