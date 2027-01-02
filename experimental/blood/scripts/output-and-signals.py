#!/usr/bin/env python3
"""Checks on the built program what the tests of the package cannot: what it does while its
output is not read, is read slowly or has gone, and how it takes SIGINT and SIGTERM.

The tests of the package put a simulated clock, network and poller under the probing loop.
Two things have no simulation: a thread, and a signal that the kernel delivers. The writer
threads of `nfspulse.outbox` and the run's end in `nfspulse.headless` are therefore checked
here, on build/nfspulse and build/nfspulse-bench, against the reference's own fake NFS
servers on loopback (harness/src/bin/fakefarm.rs).

    scripts/output-and-signals.py [--only NAME] [--one-by-one] [--list]

Every case starts its own servers and its own program, and has a time limit. Most of a case
is waiting, so six cases run at a time, each in a process of its own; `--one-by-one` runs
them in turn. Exit status 0 if every case passed, 1 if one failed.

What the cases look at:

  * The probing goes on while a stream is not read. A server that answers every call at
    once saw a call for every slot of the run, and the summary counts every one as answered,
    while standard error was a pipe that nobody read, a pipe that was read slowly, or a pipe
    whose reader had gone.
  * Notes that were left out are counted. With a slow reader, the lines that were shown and
    the numbers in the lines "N notes were not shown here" add up to the notes that the run
    had to tell, which the servers' own logs give.
  * A run that ended by itself waits for the reader of its summary for as long as it takes: a
    pager, a slow pipe. It holds no connection meanwhile, and hardly uses the processor.
  * A signal during that wait starts the five seconds in which everything is over, for both
    streams together and not for each. A second one ends the program at once.
  * A summary that was not delivered whole is a failure that is told: exit status 1 and a
    sentence on standard error, and never a program that a SIGPIPE ended.
  * What is left for standard error never keeps the program for longer than the same five
    seconds, and does not change its exit status.
  * A run ends when it is told to: within a second of SIGINT or SIGTERM with servers that
    answer nothing, with the summary of what was measured and exit status 0.
  * A server that goes away in the middle of a request costs its own probes and no others, and
    the program gets no SIGPIPE from the write.
  * A run that needs more open files than the process may have is refused before it starts,
    and a run never holds more open than was counted.
"""

import concurrent.futures
import fcntl
import json
import os
import random
import re
import resource
import signal
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROGRAM = os.path.join(HERE, "build", "nfspulse")
BENCH = os.path.join(HERE, "build", "nfspulse-bench")
FAKEFARM = os.path.join(HERE, "harness", "target", "release", "fakefarm")

GRACE_SECONDS = 5.0
# What a step may take beyond what the program's rules say, on a machine that is busy.
SPARE_SECONDS = 2.0
# Cases that run side by side. They wait far more than they work.
AT_A_TIME = 6
NOT_WHOLE = "nfspulse: standard output did not take the whole summary within the 5 s that the end of the program may take, so it was not delivered in full"
F_SETPIPE_SZ = 1031
NOT_SHOWN = re.compile(r"^nfspulse: (\d+) notes? (?:was|were) not shown here, because this output was not read fast enough$")
NOTE = re.compile(r"^127\.0\.0\.\d+: (connected|(the server closed the connection|cannot send a request: [A-Za-z ]+); reconnecting in \d+ ms)$")
OTHER_DESCRIPTORS = 16


class Failed(Exception):
    pass


def check(condition, message):
    if not condition:
        raise Failed(message)


class Farm:
    """The fake servers of one case: `healthy` that answer at once at 127.0.0.1 and up, then
    `silent` that answer nothing, then `closing` that close each connection after
    `close_after` answers."""

    def __init__(self, healthy=0, silent=0, closing=0, close_after=2):
        self.count = healthy + silent + closing
        for _ in range(20):
            port = random.randint(20000, 39999)
            arguments = [FAKEFARM, "--port", str(port), "--healthy", str(healthy), "--silent", str(silent)]
            if closing:
                arguments += ["--closing", str(closing), "--close-after-calls", str(close_after)]
            farm = subprocess.Popen(arguments, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            line = farm.stdout.readline()
            if line.startswith("{"):
                self.process, self.port = farm, json.loads(line)["port"]
                return
            farm.kill()
            farm.wait()
        raise RuntimeError("no port was free for the servers in twenty tries")

    def addresses(self):
        return [f"127.0.0.{number + 1}" for number in range(self.count)]

    def calls(self):
        """What each server saw since the last time: its connections and when each call came."""
        self.process.stdin.write("calls\n")
        self.process.stdin.flush()
        servers = []
        while True:
            record = json.loads(self.process.stdout.readline())
            if record.get("end"):
                return servers
            servers.append(record)

    def close(self):
        try:
            self.process.stdin.close()
            self.process.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            self.process.kill()
            self.process.wait()


def small_pipe():
    read_end, write_end = os.pipe()
    fcntl.fcntl(write_end, F_SETPIPE_SZ, 4096)
    return read_end, write_end


def full_pipe():
    """A pipe that takes no more: a write to it waits until somebody reads."""
    read_end, write_end = small_pipe()
    os.set_blocking(write_end, False)
    filled = 0
    try:
        while True:
            filled += os.write(write_end, b"x" * 1024)
    except BlockingIOError:
        pass
    # The flag belongs to the pipe's end, which the program inherits: it must get a pipe
    # that blocks, like any other.
    os.set_blocking(write_end, True)
    return read_end, write_end, filled


class Collector(threading.Thread):
    """Reads a pipe to its end in the background, and closes it. `source` is a descriptor,
    which becomes the collector's, or one of the pipes of a `Popen`. `pace` is the seconds
    between two reads of `chunk` bytes while `slow_until` has not passed."""

    def __init__(self, source, pace=0.0, chunk=65536, slow_until=0.0):
        super().__init__(daemon=True)
        if isinstance(source, int):
            self.descriptor = source
        else:
            # A descriptor of its own: the number of the `Popen`'s is given to another file
            # as soon as the `Popen` closes it.
            self.descriptor = os.dup(source.fileno())
            source.close()
        self.pace, self.chunk, self.slow_until = pace, chunk, slow_until
        self.data = b""
        self.start()

    def run(self):
        while True:
            slow = self.pace > 0 and time.monotonic() < self.slow_until
            if slow:
                time.sleep(self.pace)
            try:
                piece = os.read(self.descriptor, self.chunk if slow else 65536)
            except OSError:
                break
            if not piece:
                break
            self.data += piece
        os.close(self.descriptor)

    def text(self):
        self.join(timeout=10)
        return self.data.decode("utf-8", "replace")


def start(program, arguments, stdout, stderr, limit_files=None, ignore=None):
    def before():
        if ignore is not None:
            signal.signal(ignore, signal.SIG_IGN)
        if limit_files is not None:
            resource.setrlimit(resource.RLIMIT_NOFILE, (limit_files, limit_files))
    return subprocess.Popen([program] + arguments, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, preexec_fn=before)


def wait(process, seconds, what):
    try:
        return process.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
        raise Failed(f"{what}: the program had not ended after {seconds:.1f} s")


def rows_of(summary):
    """{label: {probe: {"probes": n, "lost": n, "errors": n, "late": n}}} of a summary."""
    tables, label = {}, None
    lines = summary.splitlines()
    for at, line in enumerate(lines):
        # An endpoint's label is the line above the head of its table.
        if at + 1 < len(lines) and lines[at + 1].startswith("  probe ") and line and not line.startswith(" "):
            label = line
            tables[label] = {}
            continue
        words = line.split()
        if label and len(words) >= 5 and words[0] in ("handshake", "null"):
            tables[label][words[0]] = {"probes": int(words[1]), "lost": int(words[2]), "errors": int(words[3]), "late": int(words[4])}
    return tables


def run_args(farm, interval_ms, timeout_ms, count=None):
    arguments = ["--port", str(farm.port), "--interval", str(interval_ms), "--timeout", str(timeout_ms)]
    if count is not None:
        arguments += ["--count", str(count)]
    return arguments + farm.addresses()


def healthy_saw_every_slot(farm, tables, count, healthy):
    """The servers that answer at once saw one call for each slot, and the summary has each
    as answered. A loop that had waited for a reader would not have got there."""
    seen = farm.calls()
    for number in range(healthy):
        label = f"127.0.0.{number + 1}"
        check(label in tables and "null" in tables[label], f"the summary has no null row for {label}")
        row = tables[label]["null"]
        check(row["probes"] == count and row["lost"] == 0 and row["errors"] == 0, f"{label}: the summary says {row} for {count} slots")
        arrivals = seen[number]["at_us"]
        check(len(arrivals) == count, f"{label}: the server saw {len(arrivals)} calls for {count} slots")
        gaps = [later - earlier for earlier, later in zip(arrivals, arrivals[1:])]
        check(max(gaps) < 1_000_000, f"{label}: {max(gaps) / 1000:.0f} ms passed between two calls, so the probing stood still")
    return seen


# ---------------------------------------------------------------------------------------------
# The cases
# ---------------------------------------------------------------------------------------------

def case_finite_run():
    """A counted run with both streams read: the summary, nothing on standard error, status 0."""
    farm = Farm(healthy=2)
    try:
        process = start(PROGRAM, run_args(farm, 10, 500, 60), subprocess.PIPE, subprocess.PIPE)
        out, err = Collector(process.stdout), Collector(process.stderr)
        status = wait(process, 0.6 + SPARE_SECONDS + 3, "a counted run")
        tables = rows_of(out.text())
        check(status == 0, f"exit status {status}")
        check(err.text() == "", f"standard error is not empty: {err.text()!r}")
        healthy_saw_every_slot(farm, tables, 60, 2)
        return "60 probes of 2 endpoints answered, status 0"
    finally:
        farm.close()


def stopped_by(signal_number, name, ignored=False):
    farm = Farm(healthy=2, silent=2)
    try:
        started = time.monotonic()
        # Without --count, and with a pipe for its output, the program probes until it is told
        # to stop. Two of the servers answer nothing, so calls are in flight when it is told.
        process = start(PROGRAM, run_args(farm, 10, 2000), subprocess.PIPE, subprocess.PIPE, ignore=signal_number if ignored else None)
        out, err = Collector(process.stdout), Collector(process.stderr)
        time.sleep(1.5)
        check(process.poll() is None, f"the run without --count ended by itself after {time.monotonic() - started:.1f} s with status {process.returncode}")
        told = time.monotonic()
        process.send_signal(signal_number)
        status = wait(process, 1.0 + SPARE_SECONDS, f"after {name}")
        took = time.monotonic() - told
        tables = rows_of(out.text())
        check(status == 0, f"exit status {status}, and standard error says {err.text()!r}")
        check(took < 1.0, f"the program took {took:.2f} s to end after {name}")
        seen = farm.calls()
        for number in range(2):
            label = f"127.0.0.{number + 1}"
            row = tables.get(label, {}).get("null")
            check(row is not None, f"the summary has no null row for {label}")
            arrived = len(seen[number]["at_us"])
            check(100 <= row["probes"] <= 160, f"{label}: {row['probes']} probes in a second and a half of a probe every 10 ms")
            # A call that was on its way when the run was stopped has no outcome and is in no figure.
            check(row["lost"] == 0 and 0 <= arrived - row["probes"] <= 2, f"{label}: the summary has {row}, the server saw {arrived} calls")
        for number in range(2, 4):
            row = tables.get(f"127.0.0.{number + 1}", {}).get("null")
            # No call to a silent server was two seconds old, so none has an outcome.
            check(row is not None and row["probes"] == 0, f"a silent server's calls have outcomes before their timeout: {row}")
        return f"ended {took * 1000:.0f} ms after {name} with its summary, status 0"
    finally:
        farm.close()


def case_sigint():
    """A run without --count ends within a second of SIGINT, with its summary and status 0."""
    return stopped_by(signal.SIGINT, "SIGINT")


def case_sigint_while_waiting():
    """SIGINT while nothing is due for more than half a second ends the run at once: the program
    does not sleep through it."""
    farm = Farm(healthy=1)
    try:
        # A probe a second. The first is due 50 ms after the program is ready, the first
        # handshake 250 ms later, and then nothing until the second probe.
        process = start(PROGRAM, run_args(farm, 1000, 2000), subprocess.PIPE, subprocess.PIPE)
        out, err = Collector(process.stdout), Collector(process.stderr)
        time.sleep(0.45)
        check(process.poll() is None, f"the run ended by itself with status {process.returncode}")
        told = time.monotonic()
        process.send_signal(signal.SIGINT)
        status = wait(process, 1.0 + SPARE_SECONDS, "after SIGINT with nothing due")
        took = time.monotonic() - told
        check(status == 0, f"exit status {status}, and standard error says {err.text()!r}")
        row = rows_of(out.text())["127.0.0.1"]
        check(row["null"]["probes"] == 1 and row["handshake"]["probes"] == 1, f"the summary says {row}, so the signal did not come between the two")
        check(took < 0.3, f"the program took {took:.2f} s to end, with its next probe due some 0.6 s after the signal")
        return f"ended {took * 1000:.0f} ms after SIGINT, some 600 ms before anything was due, status 0"
    finally:
        farm.close()


def case_sigterm():
    """The same for SIGTERM."""
    return stopped_by(signal.SIGTERM, "SIGTERM")


def case_sighup():
    """The same for SIGHUP, which a terminal sends when it is closed, and also when the program
    was started with it ignored, as nohup does. The reference handles all three signals, and
    does so whatever it was started with."""
    plain = stopped_by(signal.SIGHUP, "SIGHUP")
    return plain + "; started with it ignored: " + stopped_by(signal.SIGHUP, "SIGHUP", ignored=True)


def deaf_listener():
    """A listener on loopback that answers no SYN: its queue of connections holds one, which
    is there already."""
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.bind(("127.0.0.1", 0))
    listener.listen(0)
    port = listener.getsockname()[1]
    fillers = []
    for _ in range(3):
        filler = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        filler.setblocking(False)
        filler.connect_ex(("127.0.0.1", port))
        fillers.append(filler)
        time.sleep(0.05)
    # The last of them must be without an answer, or the trick does not work on this kernel.
    last = fillers[-1]
    pending = last.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR) == 0
    try:
        last.getpeername()
        pending = False
    except OSError:
        pass
    return listener, fillers, port, pending


def case_signal_while_connecting():
    """A signal while the connections are being opened ends the program at once, without a
    summary and with the status of the signal."""
    listener, fillers, port, pending = deaf_listener()
    try:
        check(pending, "could not make a listener that answers no connection on this kernel; the case was not run")
        results = []
        for signal_number, name, expected in ((signal.SIGINT, "SIGINT", 130), (signal.SIGTERM, "SIGTERM", 143)):
            process = start(PROGRAM, ["--port", str(port), "--interval", "100", "--timeout", "8000", "--count", "5", "127.0.0.1"], subprocess.PIPE, subprocess.PIPE)
            out, err = Collector(process.stdout), Collector(process.stderr)
            time.sleep(0.7)
            check(process.poll() is None, f"the program ended by itself with status {process.returncode}")
            told = time.monotonic()
            process.send_signal(signal_number)
            status = wait(process, 1.0 + SPARE_SECONDS, f"after {name} while connecting")
            took = time.monotonic() - told
            check(status == expected, f"exit status {status} after {name}, expected {expected}; it wrote {out.text()!r} and {err.text()!r}")
            check(took < 1.0, f"the program took {took:.2f} s to end after {name}")
            check(out.text() == "" and err.text() == "", f"it wrote {out.text()!r} and {err.text()!r}")
            results.append(f"{name}: status {status} after {took * 1000:.0f} ms")
        return "; ".join(results)
    finally:
        for filler in fillers:
            filler.close()
        listener.close()


def case_stderr_not_read():
    """Standard error is a pipe that is full and that nobody reads. The probing goes on, the
    summary is delivered, and the program ends within five seconds of that, with status 0:
    what there is to say about connections holds up no end."""
    farm = Farm(healthy=2, closing=8, close_after=2)
    try:
        read_end, write_end, _ = full_pipe()
        started = time.monotonic()
        process = start(PROGRAM, run_args(farm, 5, 500, 600), subprocess.PIPE, write_end)
        os.close(write_end)
        out = Collector(process.stdout)
        status = wait(process, 3.1 + GRACE_SECONDS + SPARE_SECONDS + 2, "with standard error not read")
        took = time.monotonic() - started
        os.close(read_end)
        tables = rows_of(out.text())
        check(status == 0, f"exit status {status}")
        seen = healthy_saw_every_slot(farm, tables, 600, 2)
        closes = sum(len(server["at_us"]) // 2 for server in seen[2:])
        check(closes >= 40, f"the closing servers closed only {closes} connections, so there was little to say")
        check(took >= 3.0 + GRACE_SECONDS - 0.5, f"the program ended after {took:.1f} s, before the writer of standard error had its five seconds")
        check(took <= 3.1 + GRACE_SECONDS + SPARE_SECONDS, f"the program took {took:.1f} s for a run of 3 s")
        return f"every slot probed while {2 * closes} notes had no reader; ended {took - 3.05:.1f} s after the run, status 0"
    finally:
        farm.close()


def notes_to_tell(seen, tables, first):
    """The fewest and the most notes that a run had to tell about the closing servers
    `seen[first:]`, from the connections that those servers logged.

    A server sees the run's RPC connections and its handshakes, and the summary says how many
    handshakes there were. The first RPC connection is made before the run and has no note.
    Each later one has two: that the connection before it was lost, and that it is up. The
    last may have been lost as well before the run ended, which is one more.

    The servers' logs of calls do not tell this. A server that closes a connection after two
    calls has logged more than two if more had arrived by the time it read them.
    """
    fewest = most = 0
    for server, rows in list(zip(seen, tables.values()))[first:]:
        later = server["connections"] - rows["handshake"]["probes"] - 1
        fewest += 2 * later
        most += 2 * later + 1
    return fewest, most


def case_stderr_read_slowly():
    """Standard error is read a few lines at a time. Notes are left out, every slot is probed
    all the same, and the lines that say how many were left out account for each of them."""
    farm = Farm(healthy=2, closing=60, close_after=2)
    try:
        read_end, write_end = small_pipe()
        started = time.monotonic()
        process = start(BENCH, run_args(farm, 5, 500, 600), subprocess.PIPE, write_end)
        os.close(write_end)
        # Some 400 notes a second are made. The reader takes 200 bytes every 20 ms, three
        # lines or so, until half a second after the run has ended: so the queue is full when
        # the stream is closed. Then it reads as fast as it can.
        err = Collector(read_end, pace=0.02, chunk=200, slow_until=started + 3.05 + 0.5)
        out = Collector(process.stdout)
        status = wait(process, 3.1 + GRACE_SECONDS + SPARE_SECONDS + 2, "with standard error read slowly")
        took = time.monotonic() - started
        tables = rows_of(out.text())
        check(status == 0, f"exit status {status}")
        seen = healthy_saw_every_slot(farm, tables, 600, 2)
        shown = left_out = gaps = 0
        figures = None
        for line in err.text().splitlines():
            match = NOT_SHOWN.match(line)
            if match:
                left_out += int(match.group(1))
                gaps += 1
            elif line.startswith("nfspulse-bench: "):
                figures = json.loads(line[len("nfspulse-bench: "):])
            else:
                # A connection that its server closed is found out by a read that ends, or by
                # a write that fails, whichever comes first.
                check(NOTE.match(line) is not None, f"a line that is neither a note nor a count of notes: {line!r}")
                shown += 1
        check(left_out > 100, f"only {left_out} notes were left out, so the reader was not slow enough for this case")
        # The line with the run's figures is a note like the others: it was shown, or it is
        # in a count.
        total = shown + left_out - (0 if figures else 1)
        fewest, most = notes_to_tell(seen, tables, 2)
        check(fewest <= total <= most, f"{shown} notes shown and {left_out} said to be left out make {total}, but by the connections in the servers' logs the run had between {fewest} and {most} to tell")
        exact = ""
        if figures:
            told = sum(endpoint["connections"] - 1 + endpoint["lost_links"] for endpoint in figures["endpoints"])
            check(total == told, f"{shown} shown and {left_out} left out make {total}, but the program counted {told} connections made and lost during the run")
            exact = f", exactly the {told} that the program counted"
        return f"every slot probed; {shown} notes shown and {left_out} left out in {gaps} counts: {total} of {fewest} to {most} by the servers' logs{exact}; status 0 after {took:.1f} s"
    finally:
        farm.close()


def case_stderr_gone():
    """The reader of standard error has gone. The run goes on and delivers its summary."""
    farm = Farm(healthy=2, closing=8, close_after=2)
    try:
        read_end, write_end = os.pipe()
        os.close(read_end)
        process = start(PROGRAM, run_args(farm, 5, 500, 400), subprocess.PIPE, write_end)
        os.close(write_end)
        out = Collector(process.stdout)
        status = wait(process, 2.1 + SPARE_SECONDS + 2, "with the reader of standard error gone")
        check(status == 0, f"exit status {status}" + (" (the program was ended by SIGPIPE)" if status == -signal.SIGPIPE else ""))
        healthy_saw_every_slot(farm, rows_of(out.text()), 400, 2)
        return "every slot probed and the summary delivered, status 0"
    finally:
        farm.close()


def waits_for_its_reader(process, seconds):
    """Looks at the program, which has ended its run and waits for a reader, for `seconds`: it
    is there all the time, has no socket open and hardly uses the processor."""
    def processor():
        with open(f"/proc/{process.pid}/stat") as file:
            fields = file.read().rpartition(")")[2].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    before = processor()
    time.sleep(seconds)
    check(process.poll() is None, f"the program ended with status {process.returncode} while its summary was not read")
    used = processor() - before
    check(used <= 0.02 * seconds + 0.05, f"the program used {used:.2f} s of the processor in {seconds:.1f} s of waiting")
    held = [os.readlink(f"/proc/{process.pid}/fd/{name}") for name in os.listdir(f"/proc/{process.pid}/fd")]
    sockets = [name for name in held if name.startswith("socket:")]
    check(not sockets, f"the program holds {len(sockets)} sockets while it waits for the reader of its summary")


def whole_summary(text, endpoints, count):
    """Checks that `text` is a summary of `endpoints` with `count` probes each, to its end."""
    tables = rows_of(text)
    check(len(tables) == endpoints and all(table["null"]["probes"] == count for table in tables.values()), f"the summary has {len(tables)} endpoints")
    check(text.startswith("nfspulse summary") and text.rstrip().endswith("that."), f"the summary is not whole: it ends with {text[-60:]!r}")


def case_stdout_paused():
    """A counted run ends by itself while its reader does nothing for well over five seconds.
    The program waits, and when the reader goes on it gets the whole summary: status 0."""
    farm = Farm(healthy=40)
    try:
        read_end, write_end = small_pipe()
        process = start(PROGRAM, run_args(farm, 20, 500, 25), write_end, subprocess.PIPE)
        os.close(write_end)
        err = Collector(process.stderr)
        # The first screen, as a pager takes it. Then nothing for a while.
        first = os.read(read_end, 2048)
        time.sleep(0.5)
        waits_for_its_reader(process, GRACE_SECONDS + 2.0)
        text = first.decode() + Collector(read_end).text()
        status = wait(process, SPARE_SECONDS, "after its reader had gone on")
        check(status == 0, f"exit status {status}; standard error says {err.text()!r}")
        check(err.text() == "", f"standard error says {err.text()!r}")
        whole_summary(text, 40, 25)
        healthy_saw_every_slot(farm, rows_of(text), 25, 40)
        return f"waited {GRACE_SECONDS + 2.5:.1f} s without a socket, then delivered {len(text)} bytes, status 0"
    finally:
        farm.close()


def case_stdout_read_slowly():
    """A summary that is read a little at a time, for longer than five seconds in all, is
    delivered whole."""
    farm = Farm(healthy=40)
    try:
        read_end, write_end = small_pipe()
        started = time.monotonic()
        process = start(PROGRAM, run_args(farm, 20, 500, 25), write_end, subprocess.PIPE)
        os.close(write_end)
        # Some 14 KiB of summary, 256 bytes every 150 ms: eight seconds.
        out = Collector(read_end, pace=0.15, chunk=256, slow_until=started + 60)
        err = Collector(process.stderr)
        status = wait(process, 30, "with standard output read slowly")
        took = time.monotonic() - started
        check(status == 0, f"exit status {status}; standard error says {err.text()!r}")
        text = out.text()
        whole_summary(text, 40, 25)
        check(took > 0.6 + GRACE_SECONDS, f"the program ended after {took:.1f} s, so the reader was not slow enough for this case")
        return f"{len(text)} bytes delivered in {took:.1f} s, status 0"
    finally:
        farm.close()


def drained_until_told(signals, resumes=False, notes_full=False):
    """A counted run that has ended by itself and waits for a reader that does nothing. After a
    second and a half it gets `signals`, 1 s apart. Returns (status, seconds from the last
    signal to its end, seconds from the first one, what standard output got, standard error)."""
    farm = Farm(healthy=40)
    try:
        read_end, write_end = small_pipe()
        if notes_full:
            notes_read, notes_write, _ = full_pipe()
        process = start(PROGRAM, run_args(farm, 20, 500, 25), write_end, notes_write if notes_full else subprocess.PIPE)
        os.close(write_end)
        if notes_full:
            os.close(notes_write)
        err = None if notes_full else Collector(process.stderr)
        time.sleep(0.55)
        # Longer than five seconds with both streams blocked: neither alone ends the wait.
        waits_for_its_reader(process, GRACE_SECONDS + 1.0 if notes_full else 1.0)
        told = []
        for number in signals:
            if told:
                time.sleep(1.0)
                check(process.poll() is None, f"the program ended with status {process.returncode} a second after it was told to stop, and not at the end of its five seconds")
            told.append(time.monotonic())
            process.send_signal(number)
        out = None
        if resumes:
            time.sleep(1.5)
            check(process.poll() is None, f"the program ended with status {process.returncode} before its five seconds were over")
            out = Collector(read_end)
        status = wait(process, GRACE_SECONDS + SPARE_SECONDS, "after it was told to stop with its summary not read")
        ended = time.monotonic()
        text = (out or Collector(read_end)).text()
        if notes_full:
            os.close(notes_read)
        return status, ended - told[-1], ended - told[0], text, err.text() if err else None
    finally:
        farm.close()


def case_signal_while_draining():
    """A signal while a finished run waits for its reader starts five seconds. A reader that
    goes on within them gets the whole summary, and the status is 0. With one that does not,
    the program ends after them, says that the summary was not delivered whole, with status 1."""
    status, _, took, text, err = drained_until_told([signal.SIGINT], resumes=True)
    check(status == 0, f"exit status {status} though the reader went on in time; standard error says {err!r}")
    whole_summary(text, 40, 25)
    check(took <= 1.5 + SPARE_SECONDS, f"the program took {took:.1f} s to end though its reader had gone on")
    first = f"a reader that went on after 1.5 s got all {len(text)} bytes, status 0"
    status, _, took, text, err = drained_until_told([signal.SIGTERM])
    check(status == 1, f"exit status {status} with a reader that did not go on, expected 1")
    check(NOT_WHOLE in err, f"standard error says {err!r}")
    check(text.startswith("nfspulse summary") and not text.rstrip().endswith("that."), "the whole summary arrived, so the pipe was not small enough for this case")
    check(GRACE_SECONDS - 0.5 <= took <= GRACE_SECONDS + 1.0, f"the program ended {took:.1f} s after the signal")
    return f"{first}; without one it ended {took:.1f} s after the signal, said so, status 1"


def case_two_signals_while_draining():
    """A second signal while a finished run waits for its reader ends the program at once, with
    the status of that signal."""
    results = []
    for second, expected in ((signal.SIGINT, 130), (signal.SIGTERM, 143)):
        status, took, _, _, _ = drained_until_told([signal.SIGINT, second])
        check(status == expected, f"exit status {status} after a second signal, expected {expected}")
        check(took < 1.0, f"the program took {took:.2f} s to end after the second signal")
        results.append(f"status {status}, {took * 1000:.0f} ms after the second signal")
    return "; ".join(results)


def case_both_not_read():
    """Nobody reads either stream. A finished run waits for the reader of its summary all the
    same. Told to stop, it is over within five seconds, and not within five for each stream."""
    status, _, took, _, _ = drained_until_told([signal.SIGINT], notes_full=True)
    check(status == 1, f"exit status {status}, expected 1")
    check(GRACE_SECONDS - 0.5 <= took <= GRACE_SECONDS + 1.0, f"the program ended {took:.1f} s after the signal: the two streams share five seconds")
    return f"ended {took:.1f} s after the signal, status 1"


def case_stop_with_both_not_read():
    """A run without --count is told to stop while nobody reads either stream: it is over within
    five seconds of the signal, with status 1."""
    farm = Farm(healthy=1, closing=4, close_after=2)
    try:
        read_end, write_end, _ = full_pipe()
        notes_read, notes_write, _ = full_pipe()
        process = start(PROGRAM, run_args(farm, 10, 500), write_end, notes_write)
        os.close(write_end)
        os.close(notes_write)
        time.sleep(1.0)
        check(process.poll() is None, f"the run ended by itself with status {process.returncode}")
        told = time.monotonic()
        process.send_signal(signal.SIGINT)
        status = wait(process, 2 * GRACE_SECONDS + SPARE_SECONDS, "after SIGINT with neither stream read")
        took = time.monotonic() - told
        os.close(read_end)
        os.close(notes_read)
        check(status == 1, f"exit status {status}, expected 1")
        check(GRACE_SECONDS - 0.5 <= took <= GRACE_SECONDS + 1.0, f"the program ended {took:.1f} s after SIGINT")
        return f"ended {took:.1f} s after the signal, status 1"
    finally:
        farm.close()


def case_stdout_not_read_and_told_to_stop():
    """A run without --count whose output is not read is told to stop: it ends within the
    five seconds with status 1, or at once with status 130 when it is told a second time."""
    results = []
    for second_signal in (False, True):
        farm = Farm(healthy=1, silent=1)
        try:
            read_end, write_end, _ = full_pipe()
            process = start(PROGRAM, run_args(farm, 10, 2000), write_end, subprocess.PIPE)
            os.close(write_end)
            err = Collector(process.stderr)
            time.sleep(1.0)
            check(process.poll() is None, f"the run ended by itself with status {process.returncode}")
            told = time.monotonic()
            process.send_signal(signal.SIGINT)
            if second_signal:
                time.sleep(1.0)
                check(process.poll() is None, f"the program ended with status {process.returncode} while its summary was not read, before its five seconds were over")
                again = time.monotonic()
                process.send_signal(signal.SIGINT)
                status = wait(process, 1.0 + SPARE_SECONDS, "after a second SIGINT")
                took = time.monotonic() - again
                check(status == 130, f"exit status {status} after a second SIGINT, expected 130")
                check(took < 1.0, f"the program took {took:.2f} s to end after the second SIGINT")
                results.append(f"told twice: status 130, {took * 1000:.0f} ms after the second")
            else:
                status = wait(process, GRACE_SECONDS + SPARE_SECONDS, "after SIGINT with standard output not read")
                took = time.monotonic() - told
                check(status == 1, f"exit status {status}, expected 1")
                check(GRACE_SECONDS - 0.5 <= took <= GRACE_SECONDS + 1.0, f"the program ended {took:.1f} s after SIGINT")
                check(NOT_WHOLE in err.text(), f"standard error says {err.text()!r}")
                results.append(f"told once: status 1 after {took:.1f} s, and said so")
            os.close(read_end)
        finally:
            farm.close()
    return "; ".join(results)


def case_stdout_goes_away():
    """The reader of standard output takes a part of the summary, waits, and leaves, as a pager
    that is quit: a failure that is told, with status 1, as soon as it has left."""
    farm = Farm(healthy=40)
    try:
        read_end, write_end = small_pipe()
        process = start(PROGRAM, run_args(farm, 20, 500, 25), write_end, subprocess.PIPE)
        os.close(write_end)
        err = Collector(process.stderr)
        os.read(read_end, 2048)
        time.sleep(0.5)
        waits_for_its_reader(process, 1.0)
        left = time.monotonic()
        os.close(read_end)
        status = wait(process, SPARE_SECONDS, "after its reader had left")
        took = time.monotonic() - left
        check(status != -signal.SIGPIPE, "the program was ended by SIGPIPE")
        check(status == 1, f"exit status {status}")
        check("nfspulse: cannot write the summary: " in err.text(), f"standard error says {err.text()!r}")
        return f"status 1, {took * 1000:.0f} ms after the reader had left; standard error says: {err.text().strip()}"
    finally:
        farm.close()


def case_server_resets():
    """Servers close their connections while requests are being written to them. Some writes
    fail for it with a broken pipe. The program, which does not ignore SIGPIPE, goes on, and a
    server that answers sees a call for every slot."""
    farm = Farm(healthy=2, closing=60, close_after=2)
    try:
        process = start(PROGRAM, run_args(farm, 1, 500, 3000), subprocess.PIPE, subprocess.PIPE)
        out, err = Collector(process.stdout), Collector(process.stderr)
        time.sleep(0.5)
        # Were the signal ignored or blocked, this case would prove nothing about the writes.
        with open(f"/proc/{process.pid}/status") as file:
            masks = {line.split(":")[0]: int(line.split()[1], 16) for line in file if line.startswith(("SigIgn", "SigBlk", "SigCgt"))}
        bit = 1 << (signal.SIGPIPE - 1)
        check(not any(mask & bit for mask in masks.values()), f"SIGPIPE is ignored, blocked or caught: {masks}")
        status = wait(process, 30, "with servers that close their connections")
        check(status != -signal.SIGPIPE, "the program was ended by SIGPIPE")
        check(status == 0, f"exit status {status}: {err.text()[-300:]!r}")
        broken = err.text().count("cannot send a request: Broken pipe")
        check(broken > 0, "no write failed with a broken pipe, so this case shows nothing")
        tables = rows_of(out.text())
        for number in range(2):
            row = tables[f"127.0.0.{number + 1}"]["null"]
            check(row["probes"] == 3000 and row["errors"] == 0, f"a healthy server's row says {row}")
        return f"{broken} writes failed with a broken pipe, and the run went on to its end, status 0"
    finally:
        farm.close()


def case_stdout_gone():
    """The reader of standard output has gone: a failure that is told, with status 1, and not
    a program that SIGPIPE ended."""
    farm = Farm(healthy=2)
    try:
        read_end, write_end = os.pipe()
        os.close(read_end)
        process = start(PROGRAM, run_args(farm, 10, 500, 50), write_end, subprocess.PIPE)
        os.close(write_end)
        err = Collector(process.stderr)
        status = wait(process, 0.6 + SPARE_SECONDS + 2, "with the reader of standard output gone")
        check(status != -signal.SIGPIPE, "the program was ended by SIGPIPE")
        check(status == 1, f"exit status {status}")
        check("nfspulse: cannot write the summary: " in err.text(), f"standard error says {err.text()!r}")
        return f"status 1, and standard error says: {err.text().strip()}"
    finally:
        farm.close()


def case_both_gone():
    """The readers of both streams have gone: status 1, promptly."""
    farm = Farm(healthy=1, closing=2, close_after=2)
    try:
        read_end, write_end = os.pipe()
        os.close(read_end)
        started = time.monotonic()
        process = start(PROGRAM, run_args(farm, 10, 500, 50), write_end, write_end)
        os.close(write_end)
        status = wait(process, 0.6 + SPARE_SECONDS + 2, "with both readers gone")
        took = time.monotonic() - started
        check(status == 1, f"exit status {status}")
        seen = farm.calls()
        check(len(seen[0]["at_us"]) == 50, f"the healthy server saw {len(seen[0]['at_us'])} calls for 50 slots")
        return f"every slot probed, status 1 after {took:.1f} s"
    finally:
        farm.close()


def case_stdout_without_room():
    """Standard output is a device without room: a failure that is told, with status 1."""
    farm = Farm(healthy=1)
    try:
        with open("/dev/full", "wb") as full:
            process = start(PROGRAM, run_args(farm, 10, 500, 20), full, subprocess.PIPE)
            err = Collector(process.stderr)
            status = wait(process, 0.3 + SPARE_SECONDS + 2, "with standard output on /dev/full")
        check(status == 1, f"exit status {status}")
        check("nfspulse: cannot write the summary: " in err.text(), f"standard error says {err.text()!r}")
        return f"status 1, and standard error says: {err.text().strip()}"
    finally:
        farm.close()


def case_too_few_open_files():
    """A run that needs more open files than the process may have is refused before it
    starts, with what to do about it."""
    farm = Farm(healthy=3)
    try:
        need = 2 * 3 + OTHER_DESCRIPTORS
        process = start(PROGRAM, run_args(farm, 10, 500, 10), subprocess.PIPE, subprocess.PIPE, limit_files=need - 1)
        out, err = Collector(process.stdout), Collector(process.stderr)
        status = wait(process, 5, "with too few open files")
        check(status == 1, f"exit status {status}")
        expected = f"nfspulse: 3 endpoints need {need} open files, two for each endpoint and {OTHER_DESCRIPTORS} more, and this process may have {need - 1}; raise the limit (ulimit -n {need}), or give at most 2 endpoints\n"
        check(err.text() == expected, f"standard error says {err.text()!r}")
        check(out.text() == "" and all(len(server["at_us"]) == 0 for server in farm.calls()), "the run was started all the same")
        # With exactly what is needed, the run is made.
        process = start(PROGRAM, run_args(farm, 10, 500, 10), subprocess.PIPE, subprocess.PIPE, limit_files=need)
        out, err = Collector(process.stdout), Collector(process.stderr)
        status = wait(process, 5, "with just enough open files")
        check(status == 0, f"exit status {status} with a limit of {need}: {err.text()!r}")
        return f"refused with a limit of {need - 1} open files, carried out with {need}"
    finally:
        farm.close()


def case_descriptors_held():
    """What a run really holds open stays within what is counted before the run: two for
    each endpoint and 16 more. Half of the servers close their connections all the time."""
    return descriptors_held(Farm(healthy=20, closing=20, close_after=2), 2, [])


def case_descriptors_held_with_an_export():
    """The same with an export: three for each endpoint, as the file handle is asked for over a
    connection of its own. The silent servers never hand it out, so they are asked all the
    time, with the connection to the NFS port and a handshake open beside it."""
    farm = Farm(healthy=10, silent=20, closing=10, close_after=2)
    return descriptors_held(farm, 3, ["--export", "/export", "--mount-port", str(farm.port)])


def descriptors_held(farm, each, extra):
    endpoints = farm.count
    try:
        process = start(PROGRAM, extra + run_args(farm, 5, 500), subprocess.PIPE, subprocess.DEVNULL)
        out = Collector(process.stdout)
        counts, sockets, others = [], [], []
        until = time.monotonic() + 4.0
        while time.monotonic() < until:
            try:
                names = os.listdir(f"/proc/{process.pid}/fd")
            except OSError:
                break
            kinds = []
            for name in names:
                try:
                    kinds.append(os.readlink(f"/proc/{process.pid}/fd/{name}"))
                except OSError:
                    # Closed since the list was made: a socket, as nothing else is closed
                    # during a run.
                    kinds.append("socket:")
            counts.append(len(names))
            sockets.append(sum(1 for kind in kinds if kind.startswith("socket:")))
            others.append(len(kinds) - sockets[-1])
            time.sleep(0.01)
        process.send_signal(signal.SIGINT)
        status = wait(process, 1.0 + SPARE_SECONDS, "after SIGINT")
        out.text()
        check(status == 0, f"exit status {status}")
        check(len(counts) > 100, f"only {len(counts)} looks at the open files")
        most = max(counts)
        check(most <= each * endpoints + OTHER_DESCRIPTORS, f"{most} open files with {endpoints} endpoints, above the {each * endpoints + OTHER_DESCRIPTORS} that are counted before a run")
        check(max(sockets) <= each * endpoints, f"{max(sockets)} sockets with {endpoints} endpoints: more than {each} for each")
        beside = max(others)
        check(beside <= OTHER_DESCRIPTORS, f"{beside} open files that are no sockets, above the {OTHER_DESCRIPTORS} that are counted")
        return f"in {len(counts)} looks at most {most} open files with {endpoints} endpoints: at most {max(sockets)} sockets, and {beside} other files of {OTHER_DESCRIPTORS} counted"
    finally:
        farm.close()


CASES = [
    ("finite-run", case_finite_run),
    ("sigint", case_sigint),
    ("sigint-while-waiting", case_sigint_while_waiting),
    ("sigterm", case_sigterm),
    ("sighup", case_sighup),
    ("signal-while-connecting", case_signal_while_connecting),
    ("stderr-not-read", case_stderr_not_read),
    ("stderr-read-slowly", case_stderr_read_slowly),
    ("stderr-gone", case_stderr_gone),
    ("stdout-paused", case_stdout_paused),
    ("stdout-read-slowly", case_stdout_read_slowly),
    ("signal-while-draining", case_signal_while_draining),
    ("two-signals-while-draining", case_two_signals_while_draining),
    ("both-not-read", case_both_not_read),
    ("stop-with-both-not-read", case_stop_with_both_not_read),
    ("stdout-not-read-and-told-to-stop", case_stdout_not_read_and_told_to_stop),
    ("stdout-goes-away", case_stdout_goes_away),
    ("stdout-gone", case_stdout_gone),
    ("both-gone", case_both_gone),
    ("stdout-without-room", case_stdout_without_room),
    ("server-resets", case_server_resets),
    ("too-few-open-files", case_too_few_open_files),
    ("descriptors-held", case_descriptors_held),
    ("descriptors-held-with-an-export", case_descriptors_held_with_an_export),
]


def run_case(name, case):
    """Runs one case here. True if it passed."""
    try:
        print(f"passed  {name}: {case()}", flush=True)
        return True
    except Failed as failure:
        print(f"FAILED  {name}: {failure}", flush=True)
        return False


def run_apart(name):
    """Runs one case in a process of its own, prints what it printed, and says if it passed."""
    done = subprocess.run([sys.executable, "-I", os.path.abspath(__file__), "--exactly", name], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    text = done.stdout.rstrip()
    if done.returncode not in (0, 1) or not text.startswith(("passed", "FAILED")):
        text = f"FAILED  {name}: the case itself ended with status {done.returncode}\n{text}"
    print(text, flush=True)
    return done.returncode == 0 and text.startswith("passed")


def main():
    arguments = sys.argv[1:]
    if arguments[:1] == ["--list"]:
        for name, case in CASES:
            print(f"{name}: {' '.join(case.__doc__.split())}")
        return 0
    for needed in (PROGRAM, BENCH, FAKEFARM):
        if not os.path.exists(needed):
            print(f"{needed} is missing: run scripts/build.sh and scripts/build-reference.sh first", file=sys.stderr)
            return 1
    if arguments[:1] == ["--exactly"]:
        return 0 if run_case(arguments[1], dict(CASES)[arguments[1]]) else 1
    at_a_time = AT_A_TIME
    if "--one-by-one" in arguments:
        arguments.remove("--one-by-one")
        at_a_time = 1
    only = None
    if arguments[:1] == ["--only"] and len(arguments) == 2:
        only = arguments[1]
    elif arguments:
        print(f"unknown arguments: {' '.join(arguments)}", file=sys.stderr)
        return 2
    chosen = [name for name, _ in CASES if only is None or only in name]
    if not chosen:
        print(f"no case has {only!r} in its name", file=sys.stderr)
        return 2
    with concurrent.futures.ThreadPoolExecutor(at_a_time) as pool:
        passed = list(pool.map(run_apart, chosen))
    failed = passed.count(False)
    print(f"{len(passed)} case{'' if len(passed) == 1 else 's'}: " + ("every case passed" if failed == 0 else f"{failed} FAILED"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
