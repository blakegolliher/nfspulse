#!/usr/bin/env python3
"""Measures the Blood build and the Rust reference as probes of many servers on loopback.

The servers are the reference's own fake NFS server, many of them in one program
(harness/src/bin/fakefarm.rs), one on each of 127.0.0.1, 127.0.0.2 and so on. For every
setting, each of the two programs makes one counted run against a fresh farm. Recorded for
each run:

  * the probes that were scheduled and what became of them, from the program's summary, and
    the handshakes beside them;
  * how late each call ARRIVED AT ITS SERVER, against the timetable that fits the endpoint's
    own arrivals best, and how many arrived more than a millisecond late. This is the
    server's clock: it holds the client's lateness, the loopback interface and the time the
    server's thread took to be woken;
  * how the time between two calls of one endpoint varies (jitter);
  * the processor time of the program, the most resident memory it had and what it had in
    the second half of the run, and the most files it had open, from the kernel;
  * for the Blood build, what its reactor counted: turns, waits, events, how far behind its
    slot each request WAS WRITTEN BY THE CLIENT (the client's clock, read just before the
    write: the middle, the 99th and the 99.9th percentile and the most), how often a turn's
    budget of work ran out, the most calls a ledger held, and what the run allocated.

The two kinds of lateness are different measurements and are never mixed: "arrival behind
slot" is the server's, "written behind slot" is the client's. Only the second is a figure of
the client alone.

Then the slots are checked one by one, so that a missed slot cannot hide in a statistic:

  * every endpoint's table shows exactly the probes that were scheduled, and answered, lost
    and refused add up to them;
  * a server that was reachable for the whole run saw exactly one call for each slot, and
    from the Blood build exactly one connection for the calls and one for each handshake
    that was answered;
  * both programs made the same number of handshakes;
  * the calls of an endpoint arrived in the order of their slots, none earlier than the
    timetable says and none more than half the timeout late.

    scripts/measure-reactor.py [--quick | --suite a2] [--only NAME] [--pin] [--split K] [--seconds N] [--timeout MS] [--json FILE]

--quick runs the settings with 1 and 8 endpoints only. --only NAME runs the settings whose
name contains NAME. Exit status 0 if every slot check passed for the Blood build, 1 if not.
The reference's slot checks are shown beside them and do not change the exit status.

--suite a2 runs the settings that phase A2 asks about and no others, and judges each run of
the Blood build against the phase's proposed targets: 100 and 256 endpoints at the default
interval, 10,000 probes a second, and, to be characterised and not met, 32,000 a second. A
run counts as a qualification only on a controlled host: four processors or more, and no
other program that used more than a twentieth of one during the run. Anywhere else the
verdicts are printed as PENDING, whatever the figures say.

--timeout MS sets the probes' timeout, which is 500 ms otherwise. With silent servers, a
long timeout and a run that is longer still, a run shows what the calls in flight cost in
memory: docs/capacity.md has such runs.

--pin gives the client the first processor to itself and the servers all the others. On
loopback the servers are on the client's machine and take its processors, which servers on
a network do not; a write to a loopback socket can also hand the processor straight to the
server thread it wakes. With --pin the client's own figures (late sends, how far behind its
slot a request was written) say what one processor lets the client do. The servers then
share what is left, so the times at which calls reach them, and the latencies, say less.

--split K runs each program as K processes at the same time, each with a share of the
endpoints. For the Blood build that is K reactors on K threads without any hand-over between
them: it shows what more reactors could gain where one thread gets too little of a machine
that is busy, before any such design is built. The endpoints of one process are set apart
within the interval as usual; those of different processes are not set apart from each other.

The figures are of this machine at this moment. For every run the script works out how much
processor time went to programs other than the client, the servers and itself (the whole
machine's time outside idle, from /proc/stat, less theirs), and marks a run in which that was
more than a twentieth of one processor: such a run says little about either program. The
load average is not used for this, because it still carries the run before. The three that
used most are named, kernel threads among them: at high rates the kernel's own threads for
the loopback traffic are part of that time, and so is whatever was typed into a terminal
while the run went on. Run this on a machine that is left alone.

A setting with a hundred endpoints and a probe every millisecond asks for 100,000
probes a second, which is more than two processors give the client and 300 server threads
together: there the figures show what the machine cannot do, not what a program cannot.
"""

import json
import os
import random
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REFERENCE = os.path.join(HERE, "build", "reference", "release", "nfspulse")
BLOOD = os.path.join(HERE, "build", "nfspulse-bench")
FAKEFARM = os.path.join(HERE, "harness", "target", "release", "fakefarm")

TIMEOUT_MS = 500
DELAY_US = 2000
LATE_SEND_MS = 1.0
# A run during which other programs used more than this share of one processor is marked as
# made on a busy machine.
BUSY_SHARE = 0.05
# A controlled host for the qualification of a phase has at least this many processors.
CONTROLLED_PROCESSORS = 4
# The proposed target for how far behind its slot the client writes a request: the 99th
# percentile of a run, in milliseconds.
TARGET_BEHIND_P99_MS = 1.0
# How often the client's resident memory is read while it runs.
RSS_POLL_S = 0.05
# With --pin: the client has this processor to itself and the servers have all the others.
CLIENT_PROCESSOR = 0
PINNED = False
# How many processes of a program share out the endpoints of a run.
SPLIT = 1
TICK = os.sysconf("SC_CLK_TCK")


def machine_cpu():
    """Seconds the whole machine has spent in user and system code, and seconds its host took from it."""
    with open("/proc/stat") as f:
        fields = f.readline().split()
    user, nice, system, _idle, _iowait, _irq, _softirq, steal = (int(x) for x in fields[1:9])
    return (user + nice + system) / TICK, steal / TICK


def process_cpu(pid):
    """Seconds of processor time a running process has used, all its threads together."""
    with open(f"/proc/{pid}/stat") as f:
        text = f.read()
    fields = text[text.rindex(")") + 2:].split()
    return (int(fields[11]) + int(fields[12])) / TICK


def everyone_cpu():
    """The name, the processor time so far and the time of birth of every process and kernel
    thread there is, by id. A kernel thread's name changes with what it is doing, and an id is
    given out again, so the time of birth is what says that two readings are of one process."""
    found = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat") as f:
                text = f.read()
        except OSError:
            continue
        fields = text[text.rindex(")") + 2:].split()
        found[int(entry)] = (text[text.index("(") + 1:text.rindex(")")], (int(fields[11]) + int(fields[12])) / TICK, fields[19])
    return found


def busiest_others(before, after, not_these):
    """Who else used the processors between two readings of `everyone_cpu`: the three that used
    most, as (name, seconds). A program that started and ended between the readings is in
    neither, so the names need not add up to the whole."""
    used = []
    for pid, (name, seconds, born) in after.items():
        if pid in not_these:
            continue
        earlier = before.get(pid)
        spent = seconds - (earlier[1] if earlier and earlier[2] == born else 0.0)
        if spent >= 0.02:
            used.append((name, round(spent, 2)))
    return sorted(used, key=lambda entry: -entry[1])[:3]


def percentile(values, percent):
    """The value at the nearest rank, counted from one and rounded up."""
    ordered = sorted(values)
    if not ordered:
        return None
    rank = max(1, -(-len(ordered) * percent // 100))
    return ordered[int(rank) - 1]


class Setting:
    def __init__(self, name, interval_ms, healthy=0, delayed=0, silent=0, closing=0, unreachable=0, close_after=5):
        self.name = name
        self.interval_ms = interval_ms
        self.healthy = healthy
        self.delayed = delayed
        self.silent = silent
        self.closing = closing
        self.unreachable = unreachable
        self.close_after = close_after

    def kinds(self):
        return (["healthy"] * self.healthy + ["delayed"] * self.delayed + ["silent"] * self.silent
                + ["closing"] * self.closing + ["unreachable"] * self.unreachable)

    def endpoints(self):
        return len(self.kinds())

    def count(self, seconds):
        return max(5, seconds * 1000 // self.interval_ms)


def address_of(number):
    """Where server `number` of a farm listens: 127.0.0.1 to 127.0.0.254, then 127.0.1.1."""
    return f"127.0.{number // 254}.{number % 254 + 1}"


def a2_settings():
    """The settings that phase A2 asks about, with what each is for."""
    return [
        (Setting("100-healthy-100ms", 100, healthy=100), "target", "100 endpoints at the default interval: 1,000 probes a second"),
        (Setting("256-healthy-100ms", 100, healthy=256), "target", "256 endpoints at the default interval: 2,560 probes a second"),
        (Setting("256-mixed-100ms", 100, healthy=192, delayed=16, silent=16, closing=16, unreachable=16), "target",
         "256 endpoints at the default interval, a quarter of them failing in four ways"),
        (Setting("100-healthy-10ms", 10, healthy=100), "stretch", "10,000 probes a second over 100 endpoints"),
        (Setting("256-healthy-25ms", 25, healthy=256), "stretch", "10,240 probes a second over 256 endpoints"),
        (Setting("32-healthy-1ms", 1, healthy=32), "characterise", "32,000 probes a second over 32 endpoints"),
        (Setting("256-healthy-8ms", 8, healthy=256), "characterise", "32,000 probes a second over 256 endpoints"),
    ]


def settings():
    found = []
    for endpoints in (1, 8, 32, 100):
        for interval_ms in (1, 10, 100, 1000):
            found.append(Setting(f"{endpoints}-healthy-{interval_ms}ms", interval_ms, healthy=endpoints))
            found.append(Setting(f"{endpoints}-delayed-{interval_ms}ms", interval_ms, delayed=endpoints))
            found.append(Setting(f"{endpoints}-silent-{interval_ms}ms", interval_ms, silent=endpoints))
    # Healthy endpoints beside endpoints that fail in every way the farm can: the healthy
    # ones are compared with the run of the same number of healthy endpoints alone.
    for interval_ms in (10, 100):
        found.append(Setting(f"8-mixed-{interval_ms}ms", interval_ms, healthy=4, silent=1, closing=2, unreachable=1))
        found.append(Setting(f"32-mixed-{interval_ms}ms", interval_ms, healthy=16, delayed=4, silent=4, closing=4, unreachable=4))
    return found


def start_farm(setting):
    """Starts the servers of a setting at a port that is free on all their addresses."""
    for _ in range(20):
        port = random.randint(20000, 39999)
        arguments = [FAKEFARM, "--port", str(port)]
        for name, number in (("--healthy", setting.healthy), ("--delayed", setting.delayed),
                             ("--silent", setting.silent), ("--closing", setting.closing)):
            if number:
                arguments += [name, str(number)]
        if setting.delayed:
            arguments += ["--delay-us", str(DELAY_US)]
        if setting.closing:
            arguments += ["--close-after-calls", str(setting.close_after)]
        apart = (lambda: os.sched_setaffinity(0, os.sched_getaffinity(0) - {CLIENT_PROCESSOR})) if PINNED else None
        farm = subprocess.Popen(arguments, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, preexec_fn=apart)
        line = farm.stdout.readline()
        if line:
            return farm, json.loads(line)["port"]
        farm.wait()
    raise RuntimeError("no port was free for the servers in twenty tries")


def calls_of(farm):
    farm.stdin.write("calls\n")
    farm.stdin.flush()
    servers = []
    while True:
        record = json.loads(farm.stdout.readline())
        if record.get("end") == "calls":
            return servers
        servers.append(record)


def stop_farm(farm):
    farm.stdin.close()
    farm.wait()


def memory_kb(pid):
    """The most resident memory a running process has had so far and what it has now, in kB.
    (None, None) once it has ended."""
    most = now = None
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmHWM:"):
                    most = int(line.split()[1])
                elif line.startswith("VmRSS:"):
                    now = int(line.split()[1])
    except OSError:
        pass
    return most, now


def open_files(pid):
    """How many files a running process has open. None once it has ended."""
    try:
        return len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return None


class Spent:
    """Processor time of one or more processes that have ended."""

    def __init__(self):
        self.ru_utime = 0.0
        self.ru_stime = 0.0


def run_measured(program, setting, port, count):
    """One counted run. Returns what the program printed, how long it took, its exit status,
    the processor time the kernel charged it, and what it held: the most resident memory it
    had, the resident memory it had in the second half of the run (the middle reading), and
    the most files it had open.

    With --split K the endpoints are shared out among K processes of the program, which run
    at the same time: the first takes the first share of the addresses, and so on. What they
    printed is put together in that order, their processor time and memory are added up.

    The memory is read from /proc while the program runs, every RSS_POLL_S seconds, so growth
    in the last moments of a run can be missed. The kernel's own figure at the end (ru_maxrss)
    is of no use here: a process starts with the figure of the process that started it, and
    this script is larger than either program.
    """
    targets = [address_of(number) for number in range(setting.endpoints())]
    parts = min(SPLIT, len(targets))
    shares = [targets[len(targets) * part // parts:len(targets) * (part + 1) // parts] for part in range(parts)]
    everywhere = os.sched_getaffinity(0)
    began = time.monotonic()
    if PINNED:
        # A new process starts on the processors of the one that starts it.
        os.sched_setaffinity(0, {CLIENT_PROCESSOR})
    running = {}
    files = []
    for part, share in enumerate(shares):
        arguments = [program, "--count", str(count), "--interval", str(setting.interval_ms),
                     "--timeout", str(TIMEOUT_MS), "--port", str(port)] + share
        out = open(os.path.join(SCRATCH, f"out-{part}.txt"), "w")
        err = open(os.path.join(SCRATCH, f"err-{part}.txt"), "w")
        files += [out, err]
        pid = os.posix_spawn(program, arguments, os.environ,
                             file_actions=[(os.POSIX_SPAWN_DUP2, out.fileno(), 1), (os.POSIX_SPAWN_DUP2, err.fileno(), 2)])
        running[pid] = part
    os.sched_setaffinity(0, everywhere)
    peak_kb = {pid: None for pid in running}
    readings_kb = {pid: [] for pid in running}
    most_files = {pid: 0 for pid in running}
    spent = Spent()
    worst_status = 0
    while running:
        for pid in list(running):
            seen, now = memory_kb(pid)
            if seen is not None:
                peak_kb[pid] = seen
            if now is not None:
                readings_kb[pid].append(now)
            most_files[pid] = max(most_files[pid], open_files(pid) or 0)
            done, status, usage = os.wait4(pid, os.WNOHANG)
            if done:
                del running[pid]
                spent.ru_utime += usage.ru_utime
                spent.ru_stime += usage.ru_stime
                worst_status = worst_status or os.waitstatus_to_exitcode(status)
        if running:
            time.sleep(RSS_POLL_S)
    wall = time.monotonic() - began
    for file in files:
        file.close()
    printed, said = "", ""
    for part in range(parts):
        with open(os.path.join(SCRATCH, f"out-{part}.txt")) as out, open(os.path.join(SCRATCH, f"err-{part}.txt")) as err:
            printed += out.read()
            said += err.read()
    seen = [kb for kb in peak_kb.values() if kb is not None]
    steady = [statistics.median(readings[len(readings) // 2:]) for readings in readings_kb.values() if readings]
    held = {"peak_rss_kb": sum(seen) if seen else None, "steady_rss_kb": sum(steady) if steady else None, "open_files": sum(most_files.values())}
    return printed, said, wall, worst_status, spent, held


def rows_of(summary, probe="null"):
    """The row of `probe` of every endpoint's table, in the order of the tables."""
    rows = []
    for line in summary.split("\n"):
        words = line.split()
        if words[:1] == [probe]:
            def ms(text):
                return None if text == "n/a" else float(text)
            rows.append({
                "probes": int(words[1]), "lost": int(words[2]), "errors": int(words[3]), "late": int(words[4]),
                "min_ms": ms(words[5]), "p50_ms": ms(words[6]), "p90_ms": ms(words[7]), "p99_ms": ms(words[8]), "max_ms": ms(words[10]),
            })
    return rows


def arrivals_of(at_us, interval_ms):
    """How the calls of one endpoint kept to their timetable, as its server saw them.

    The timetable is the one that fits the arrivals best from below: slot k is due at
    `origin + k * interval`, with the origin such that no call is early and one is on time.
    """
    if not at_us:
        return None
    interval_us = interval_ms * 1000
    origin = min(at - number * interval_us for number, at in enumerate(at_us))
    lateness_ms = [(at - number * interval_us - origin) / 1000 for number, at in enumerate(at_us)]
    gaps_ms = [(after - before) / 1000 for before, after in zip(at_us, at_us[1:])]
    jitter_ms = [abs(gap - interval_ms) for gap in gaps_ms]
    return {
        "origin_us": origin,
        "in_order": all(before <= after for before, after in zip(at_us, at_us[1:])),
        "late_p50_ms": percentile(lateness_ms, 50),
        "late_p99_ms": percentile(lateness_ms, 99),
        "late_max_ms": max(lateness_ms),
        "late_share": sum(1 for late in lateness_ms if late > LATE_SEND_MS) / len(lateness_ms),
        "jitter_p50_ms": percentile(jitter_ms, 50) if jitter_ms else 0.0,
        "jitter_p99_ms": percentile(jitter_ms, 99) if jitter_ms else 0.0,
    }


def handshakes_for(setting, count):
    """How many handshakes go with `count` probes: one for every second that the run begins."""
    return -(-count * setting.interval_ms // 1000)


def slot_checks(setting, count, rows, handshakes, servers, exact_connections):
    """The checks of single slots. Returns the sentences of those that failed.

    `exact_connections` says whether the connections that a server saw are checked against
    the summary: one for the calls, which lasts the run, and one for each handshake that was
    answered. That is how the Blood build is made. The reference is not held to it here.
    """
    failed = []
    kinds = setting.kinds()
    if len(rows) != len(kinds):
        return [f"the summary has {len(rows)} tables for {len(kinds)} endpoints"]
    if len(handshakes) != len(kinds):
        return [f"the summary has {len(handshakes)} handshake rows for {len(kinds)} endpoints"]
    for number, (kind, row) in enumerate(zip(kinds, rows)):
        who = f"endpoint {number} ({kind})"
        shaken = handshakes[number]
        if shaken["probes"] != handshakes_for(setting, count):
            failed.append(f"{who}: {shaken['probes']} handshakes in the summary, where a run of {count} probes every {setting.interval_ms} ms has {handshakes_for(setting, count)}")
        if kind != "unreachable" and (shaken["lost"] or shaken["errors"]):
            failed.append(f"{who}: {shaken['lost']} handshakes lost and {shaken['errors']} refused by a server that listens")
        if kind == "unreachable" and shaken["errors"] != shaken["probes"]:
            failed.append(f"{who}: {shaken['errors']} of {shaken['probes']} handshakes refused, where nothing listens")
        if row["probes"] != count:
            failed.append(f"{who}: {row['probes']} probes in the summary for {count} slots")
        answered = row["probes"] - row["lost"] - row["errors"]
        if answered < 0:
            failed.append(f"{who}: more probes lost and refused than there were")
        if kind in ("silent", "unreachable") and row["lost"] != count:
            failed.append(f"{who}: {row['lost']} of {count} probes lost, where none can be answered")
        if kind == "unreachable":
            continue
        seen = servers[number]["at_us"]
        if kind in ("healthy", "delayed", "silent"):
            # The connection lasts the whole run, so every slot's call is written.
            if len(seen) != count:
                failed.append(f"{who}: the server saw {len(seen)} calls for {count} slots")
            expected = 1 + shaken["probes"] - shaken["lost"] - shaken["errors"]
            if exact_connections and servers[number]["connections"] != expected:
                failed.append(f"{who}: the server saw {servers[number]['connections']} connections, where one lasts the run and {expected - 1} handshakes were answered")
        else:
            if len(seen) > count:
                failed.append(f"{who}: the server saw {len(seen)} calls, more than the {count} slots")
        arrivals = arrivals_of(seen, setting.interval_ms)
        if arrivals is None:
            continue
        if not arrivals["in_order"]:
            failed.append(f"{who}: calls arrived out of the order of their slots")
        if kind in ("healthy", "delayed", "silent") and arrivals["late_max_ms"] > TIMEOUT_MS / 2:
            failed.append(f"{who}: a call arrived {arrivals['late_max_ms']:.1f} ms behind its slot")
    return failed


def one_run(program, setting, seconds):
    count = setting.count(seconds)
    farm, port = start_farm(setting)
    try:
        began = time.monotonic()
        machine_before, stolen_before = machine_cpu()
        everyone_before = everyone_cpu()
        farm_before, mine_before = process_cpu(farm.pid), sum(os.times()[:2])
        out, err, wall, status, usage, held = run_measured(program, setting, port, count)
        machine_after, stolen_after = machine_cpu()
        others_by_name = busiest_others(everyone_before, everyone_cpu(), {farm.pid, os.getpid()})
        farm_cpu = process_cpu(farm.pid) - farm_before
        mine = sum(os.times()[:2]) - mine_before
        elapsed = time.monotonic() - began
        servers = calls_of(farm)
    finally:
        stop_farm(farm)
    # The machine's figure is counted in ticks and the programs' more finely, so a few
    # hundredths of a second either way mean nothing.
    others = max(0.0, machine_after - machine_before - (usage.ru_utime + usage.ru_stime) - farm_cpu - mine)
    rows = rows_of(out)
    handshakes = rows_of(out, "handshake")
    kinds = setting.kinds()
    result = {
        "count": count, "scheduled": count * len(kinds), "status": status, "wall_s": wall,
        "cpu_s": usage.ru_utime + usage.ru_stime, "user_s": usage.ru_utime, "system_s": usage.ru_stime,
        "peak_rss_kb": held["peak_rss_kb"], "steady_rss_kb": held["steady_rss_kb"], "open_files": held["open_files"],
        "pinned": PINNED, "processes": min(SPLIT, len(kinds)),
        "servers_cpu_s": farm_cpu, "others_cpu_s": others, "others_share": others / elapsed, "others_by_name": others_by_name,
        "stolen_s": stolen_after - stolen_before, "busy": others / elapsed > BUSY_SHARE,
        "rows": rows, "handshake_rows": handshakes,
        "notes": sum(1 for line in err.split("\n") if line and not line.startswith("nfspulse-bench:")),
        "scheduled_per_s": len(kinds) * 1000 / setting.interval_ms,
        "handshakes": sum(row["probes"] for row in handshakes),
        "handshakes_lost": sum(row["lost"] for row in handshakes),
        "handshakes_refused": sum(row["errors"] for row in handshakes),
        "controlled": os.cpu_count() >= CONTROLLED_PROCESSORS and others / elapsed <= BUSY_SHARE,
    }
    result["failed_checks"] = slot_checks(setting, count, rows, handshakes, servers, program == BLOOD) if status == 0 else [f"exit status {status}: {err.strip()[:200]}"]
    result["probes"] = sum(row["probes"] for row in rows)
    result["lost"] = sum(row["lost"] for row in rows)
    result["errors"] = sum(row["errors"] for row in rows)
    result["late"] = sum(row["late"] for row in rows)
    per_endpoint = []
    for number, kind in enumerate(kinds):
        arrivals = arrivals_of(servers[number]["at_us"], setting.interval_ms) if number < len(servers) else None
        per_endpoint.append({"kind": kind, "arrivals": arrivals, "row": rows[number] if number < len(rows) else None})
    result["endpoints"] = per_endpoint
    measured = [entry["arrivals"] for entry in per_endpoint if entry["arrivals"] and entry["kind"] != "closing"]
    if measured:
        result["arrival_late_p50_ms"] = statistics.median(a["late_p50_ms"] for a in measured)
        result["arrival_late_p99_ms"] = max(a["late_p99_ms"] for a in measured)
        result["arrival_late_max_ms"] = max(a["late_max_ms"] for a in measured)
        result["arrival_late_share"] = statistics.mean(a["late_share"] for a in measured)
        result["jitter_p99_median_ms"] = statistics.median(a["jitter_p99_ms"] for a in measured)
        result["jitter_p99_worst_ms"] = max(a["jitter_p99_ms"] for a in measured)
    # The endpoints' timetables are set apart by a share of half the interval each. The
    # servers have one clock, so the timetables that fit their arrivals can be compared.
    whole = [(number, entry["arrivals"]["origin_us"]) for number, entry in enumerate(per_endpoint)
             if entry["arrivals"] and entry["kind"] in ("healthy", "delayed", "silent") and len(servers[number]["at_us"]) == count]
    if len(whole) > 1 and SPLIT == 1:
        part_us = setting.interval_ms * 1000 / 2 / len(kinds)
        first, first_origin = whole[0]
        result["stagger_off_ms"] = max(abs((origin - first_origin) - part_us * (number - first)) for number, origin in whole) / 1000
    healthy = [entry for entry in per_endpoint if entry["kind"] == "healthy" and entry["row"] and entry["row"]["p50_ms"] is not None]
    if healthy:
        result["healthy_p50_ms"] = statistics.median(entry["row"]["p50_ms"] for entry in healthy)
        result["healthy_p99_ms"] = max(entry["row"]["p99_ms"] for entry in healthy)
        result["healthy_lost"] = sum(entry["row"]["lost"] for entry in healthy)
        result["healthy_late"] = sum(entry["row"]["late"] for entry in healthy)
        result["healthy_late_p99_ms"] = max(entry["arrivals"]["late_p99_ms"] for entry in healthy if entry["arrivals"])
    # One line of figures from each process of the Blood build.
    lines = [json.loads(line[len("nfspulse-bench: "):]) for line in err.split("\n") if line.startswith("nfspulse-bench: ")]
    if lines:
        endpoints = [endpoint for figures in lines for endpoint in figures["endpoints"]]
        sent = sum(endpoint["sent"] for endpoint in endpoints)

        def total(name):
            return sum(figures[name] for figures in lines)

        def over_endpoints(name):
            return sum(endpoint.get(name, 0) for endpoint in endpoints)

        def worst(name):
            found = [figures[name] for figures in lines if figures.get(name) is not None]
            return max(found) / 1000 if found else None

        result["reactor"] = {
            "turns": total("turns"), "waits": total("waits"), "waits_without_sleep": total("waits_without_sleep"),
            "waits_with_events": total("waits_with_events"), "events": total("events"), "stale_events": total("stale_events"),
            "waits_interrupted": total("waits_interrupted"), "waits_early": total("waits_early"),
            "most_idle_turns": max(figures["most_idle_turns"] for figures in lines),
            "most_events": max(figures["most_events"] for figures in lines),
            "heap_allocations": total("heap_allocations"), "heap_bytes": total("heap_bytes"),
            "statistics_bytes": total("statistics_bytes"),
            "sent": sent, "unsent": result["scheduled"] - sent, "stale_slots": over_endpoints("stale_slots"),
            # The client's own clock, just before each write. With --split the worst of the
            # processes is shown for each percentile.
            "behind_p50_us": worst("behind_p50_ns"), "behind_p99_us": worst("behind_p99_ns"), "behind_p999_us": worst("behind_p999_ns"),
            "sends_cut": over_endpoints("sends_cut"), "slots_cut": over_endpoints("slots_cut"), "settles_cut": over_endpoints("settles_cut"),
            "reads_cut": over_endpoints("reads_cut"), "handshake_slots_cut": over_endpoints("handshake_slots_cut"),
            "repeated_events": over_endpoints("repeated_events"),
            "handshakes_started": over_endpoints("handshakes_started"), "handshakes_without_socket": over_endpoints("handshakes_without_socket"),
            "handshake_behind_most_us": max(endpoint.get("handshake_behind_most_ns", 0) for endpoint in endpoints) / 1000,
            "most_seats": max(endpoint.get("most_seats", 0) for endpoint in endpoints),
            "lost_links": over_endpoints("lost_links"), "failed_attempts": over_endpoints("failed_attempts"),
            "behind_mean_us": (sum(endpoint["behind_total_ns"] for endpoint in endpoints) / sent / 1000) if sent else None,
            "behind_most_us": max(endpoint["behind_most_ns"] for endpoint in endpoints) / 1000,
            "most_in_flight": max(endpoint["most_in_flight"] for endpoint in endpoints),
            "reads": sum(endpoint["reads"] for endpoint in endpoints),
            "stray_replies": sum(endpoint["stray_replies"] for endpoint in endpoints),
            "connections": sum(endpoint["connections"] for endpoint in endpoints),
        }
    return result


def number(value, places=3):
    return "n/a" if value is None else f"{value:.{places}f}"


def show(setting, who, r):
    late_share = 100 * r["late"] / r["probes"] if r["probes"] else 0.0
    line = (f"  {who:<9} probes {r['probes']:>7}  lost {r['lost']:>7}  errors {r['errors']:>3}  late {r['late']:>6} ({late_share:5.2f}%)"
            f"  cpu {r['cpu_s']:6.2f} s ({100 * r['cpu_s'] / r['wall_s']:5.1f}%)  rss {r['peak_rss_kb'] or 0:>6} kB at most, {r['steady_rss_kb'] or 0:.0f} kB in the second half;"
            f" {r['open_files']} files open at most;  wall {r['wall_s']:5.1f} s; servers {100 * r['servers_cpu_s'] / r['wall_s']:5.1f}%")
    print(line)
    print(f"            {r['scheduled_per_s']:.0f} probes a second scheduled; handshakes {r['handshakes']}, lost {r['handshakes_lost']}, refused {r['handshakes_refused']}")
    if "arrival_late_p50_ms" in r:
        print(f"            arrival at the server behind slot: p50 {number(r['arrival_late_p50_ms'])}  p99 {number(r['arrival_late_p99_ms'])}  max {number(r['arrival_late_max_ms'])} ms;"
              f" over 1 ms {100 * r['arrival_late_share']:5.2f}%; jitter p99 {number(r['jitter_p99_median_ms'])} (middle endpoint) {number(r['jitter_p99_worst_ms'])} (worst) ms"
              + (f"; timetables off their stagger by at most {number(r['stagger_off_ms'])} ms" if "stagger_off_ms" in r else ""))
    if "healthy_p50_ms" in r:
        print(f"            healthy endpoints: latency p50 {number(r['healthy_p50_ms'])}  p99 {number(r['healthy_p99_ms'])} ms; lost {r['healthy_lost']}; late {r['healthy_late']};"
              f" arrival behind slot p99 {number(r['healthy_late_p99_ms'])} ms")
    if "reactor" in r:
        x = r["reactor"]
        print(f"            reactor: {x['turns']} turns, {x['waits']} waits ({x['waits_without_sleep']} without sleep, {x['waits_interrupted']} interrupted, {x['waits_early']} early),"
              f" {x['events']} events (most {x['most_events']} in a wait, {x['stale_events']} stale, {x['repeated_events']} repeated), {x['reads']} reads, at most {x['most_idle_turns']} idle turns in a row")
        print(f"            client: {x['sent']} requests written, {x['unsent']} slots without one ({x['stale_slots']} because the client was too far behind);"
              f" written behind slot: mean {number(x['behind_mean_us'], 1)}  p50 {number(x['behind_p50_us'], 1)}  p99 {number(x['behind_p99_us'], 1)}  p99.9 {number(x['behind_p999_us'], 1)}  most {number(x['behind_most_us'], 1)} us;"
              f" handshakes started {x['handshakes_started']} (most {number(x['handshake_behind_most_us'], 1)} us behind, {x['handshakes_without_socket']} without a socket)")
        print(f"            budgets that ran out in a turn: writes {x['sends_cut']}, slots {x['slots_cut']}, calls given up {x['settles_cut']}, reads {x['reads_cut']}, handshake slots {x['handshake_slots_cut']};"
              f" most in flight {x['most_in_flight']} in {x['most_seats']} seats; statistics {x['statistics_bytes']} bytes; {x['heap_allocations']} allocations, {x['heap_bytes']} bytes")
    for sentence in r["failed_checks"][:12]:
        print(f"            SLOT CHECK FAILED: {sentence}")
    if len(r["failed_checks"]) > 12:
        print(f"            SLOT CHECK FAILED: and {len(r['failed_checks']) - 12} more")
    if r["busy"]:
        who = ", ".join(f"{name} {seconds:.2f} s" for name, seconds in r["others_by_name"]) or "none that lasted the run"
        print(f"            others used {100 * r['others_share']:.0f} % of a processor during this run ({r['others_cpu_s']:.2f} s; most: {who}): provisional")
    if r["stolen_s"] > 0:
        print(f"            the host took {r['stolen_s']:.2f} s of processor time from this machine during this run")


def verdicts(kind, r):
    """What a run of the Blood build comes to against the proposed targets of phase A2, as
    (what, met or not, sentence). A setting that is only characterised has no target for its
    lateness or its losses: its figures are shown, and only the accounting is judged."""
    found = [("exact accounting of every slot", not r["failed_checks"],
              "every slot has one outcome and every reachable server saw one call for each" if not r["failed_checks"] else f"{len(r['failed_checks'])} slot checks failed")]
    if kind == "characterise":
        return found
    lost = r.get("healthy_lost")
    if lost is not None:
        found.append(("no losses at healthy endpoints", lost == 0, f"{lost} probes lost at healthy endpoints"))
    p99 = r.get("reactor", {}).get("behind_p99_us")
    if p99 is not None:
        found.append((f"99th percentile of the client's send lateness at most {TARGET_BEHIND_P99_MS} ms", p99 <= TARGET_BEHIND_P99_MS * 1000, f"{p99:.1f} us"))
    return found


def main():
    arguments = sys.argv[1:]
    seconds = 5
    only = None
    json_path = None
    quick = False
    suite = None
    while arguments:
        name = arguments.pop(0)
        if name == "--quick":
            quick = True
        elif name == "--suite":
            suite = arguments.pop(0)
            if suite != "a2":
                print(f"unknown suite {suite}", file=sys.stderr)
                return 2
        elif name == "--pin":
            global PINNED
            PINNED = True
        elif name == "--timeout":
            global TIMEOUT_MS
            TIMEOUT_MS = int(arguments.pop(0))
        elif name == "--split":
            global SPLIT
            SPLIT = int(arguments.pop(0))
        elif name == "--only":
            only = arguments.pop(0)
        elif name == "--seconds":
            seconds = int(arguments.pop(0))
        elif name == "--json":
            json_path = arguments.pop(0)
        else:
            print(f"unknown argument {name}", file=sys.stderr)
            return 2
    for program in (REFERENCE, BLOOD, FAKEFARM):
        if not os.access(program, os.X_OK):
            print(f"{program} is missing: run scripts/build-reference.sh and scripts/build.sh first", file=sys.stderr)
            return 2

    print(f"{os.cpu_count()} processors; load average {os.getloadavg()[0]:.2f} {os.getloadavg()[1]:.2f} {os.getloadavg()[2]:.2f};"
          f" timeout {TIMEOUT_MS} ms; delayed servers answer after {DELAY_US / 1000} ms; about {seconds} s of probes for each run"
          + (f"; the client alone on processor {CLIENT_PROCESSOR}, the servers on the others" if PINNED else "")
          + (f"; each program as {SPLIT} processes that share out the endpoints" if SPLIT > 1 else ""))
    everything = []
    blood_failed = 0
    chosen = a2_settings() if suite == "a2" else [(setting, None, None) for setting in settings()]
    pending = missed = 0
    for setting, kind, purpose in chosen:
        if quick and setting.endpoints() > 8:
            continue
        if only is not None and only not in setting.name:
            continue
        print(f"{setting.name}: {setting.endpoints()} endpoints ({', '.join(sorted(set(setting.kinds())))}), a probe every {setting.interval_ms} ms,"
              f" {setting.count(seconds)} for each" + (f" [{kind}: {purpose}]" if kind else ""), flush=True)
        record = {"name": setting.name, "endpoints": setting.endpoints(), "interval_ms": setting.interval_ms, "kinds": setting.kinds(), "kind": kind}
        for who, program in (("reference", REFERENCE), ("blood", BLOOD)):
            result = one_run(program, setting, seconds)
            record[who] = result
            show(setting, who, result)
            if who == "blood" and result["failed_checks"]:
                blood_failed += 1
        if kind:
            result = record["blood"]
            record["verdicts"] = []
            for what, met, sentence in verdicts(kind, result):
                if not result["controlled"]:
                    word = "PENDING"
                    pending += 1
                elif met:
                    word = "met"
                else:
                    word = "NOT MET"
                    missed += 1
                record["verdicts"].append({"what": what, "met": met, "verdict": word, "measured": sentence})
                print(f"            {kind}: {what}: {sentence}: {word}" + ("" if result["controlled"] else f" (on this host the figure {'would meet' if met else 'would not meet'} it)"))
        everything.append(record)
        sys.stdout.flush()
    if json_path:
        with open(json_path, "w") as out:
            json.dump(everything, out, indent=1)
    print(f"{len(everything)} settings; the slot checks failed in {blood_failed} runs of the Blood build")
    if suite:
        if pending:
            print(f"{pending} verdicts are PENDING: this is not a controlled host ({os.cpu_count()} processors, where {CONTROLLED_PROCESSORS} are asked for,"
                  " or other programs were busy during a run). The figures above are of this machine and qualify nothing.")
        else:
            print(f"a controlled host: {missed} targets were not met")
    return 1 if blood_failed else 0


SCRATCH = os.environ.get("TMPDIR", "/tmp")

if __name__ == "__main__":
    sys.exit(main())
