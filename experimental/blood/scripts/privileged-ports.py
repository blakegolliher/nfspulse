#!/usr/bin/env python3
"""The parts of fetching a file handle that need ports below 1024, over real sockets.

    scripts/privileged-ports.py [REFERENCE [BLOOD [FAKENFS]]]

Two things cannot be tried as an ordinary user on an ordinary network: asking the port mapper, which
is always at port 111, and --reserved-port, which binds the client to a port below 1024. This script
makes a network of its own for each run (`unshare --user --map-root-user --net`), in which it may
use both, and which has nothing but a loopback interface. Root is not needed, and nothing of the
machine's network is touched or seen.

In that network runs the reference's own fake server, and a forwarder from port 111 to it, since it
answers the port mapper's calls on its one port. Both programs run against servers of their own, and
the script compares what the servers saw and which ports the connections came from.

The last part runs on the machine's own loopback, as the user who started the script: what a
program says that may not bind such a port.

Exit status 0 if every check passed, 1 if one failed, 3 if this system does not let an ordinary user
make a network.
"""

import json
import os
import re
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NAMESPACE = ["unshare", "--user", "--map-root-user", "--net"]
PORT_MAPPER, NFS, MOUNT = 100000, 100003, 100005
NAMES = {(PORT_MAPPER, 3): "GETPORT", (MOUNT, 1): "MNT", (MOUNT, 3): "UMNT", (NFS, 0): "NULL", (NFS, 1): "GETATTR"}
PROBES = 20
ADDRESS = "127.0.0.1"


class FakeServer:
    """The reference's fake server as a process of ours."""

    def __init__(self, program):
        self.process = subprocess.Popen([program], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.port = json.loads(self.process.stdout.readline())["port"]

    def calls(self):
        self.process.stdin.write("calls\n")
        self.process.stdin.flush()
        seen = []
        while True:
            line = json.loads(self.process.stdout.readline())
            if "end" in line:
                return seen
            seen.append(line)

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=10)


def forward(listener, port, own_ports):
    """Passes each connection to port 111 on to the fake server, one after another."""
    while True:
        try:
            client, _ = listener.accept()
        except OSError:
            return
        with client, socket.create_connection((ADDRESS, port)) as server:
            own_ports.add(server.getsockname()[1])

            def back():
                while data := server.recv(65536):
                    client.sendall(data)

            thread = threading.Thread(target=back, daemon=True)
            thread.start()
            try:
                while data := client.recv(65536):
                    server.sendall(data)
                server.shutdown(socket.SHUT_WR)
            except OSError:
                pass
            thread.join(timeout=5)


def connections():
    """The (one port, other port) of every TCP socket here, those that were closed lately included."""
    with open("/proc/net/tcp") as table:
        rows = [line.split() for line in table.readlines()[1:]]
    return {(int(row[1].split(":")[1], 16), int(row[2].split(":")[1], 16)) for row in rows}


def inside(program, fakenfs, options):
    """One run in a network of its own. Prints what was seen as JSON."""
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    server = FakeServer(fakenfs)
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind((ADDRESS, 111))
    listener.listen(8)
    own_ports, pairs, over = set(), set(), threading.Event()
    threading.Thread(target=forward, args=(listener, server.port, own_ports), daemon=True).start()

    def watch():
        while not over.is_set():
            pairs.update(connections())
            time.sleep(0.002)

    watcher = threading.Thread(target=watch)
    watcher.start()
    ended = subprocess.run(
        [program, "--port", str(server.port), "--count", str(PROBES), "--interval", "20", "--export", "/export", *options, ADDRESS],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=30,
    )
    time.sleep(0.05)
    over.set()
    watcher.join()
    pairs.update(connections())
    low = {"port mapper": set(), "MOUNT and NFS": set()}
    for one, other in pairs:
        for source, to in ((one, other), (other, one)):
            if source in own_ports or not 0 < source < 1024 or source == 111:
                continue
            if to == 111:
                low["port mapper"].add(source)
            elif to == server.port:
                low["MOUNT and NFS"].add(source)
    calls = [[NAMES.get((call["program"], call["procedure"]), "another call"), call["uid"], call["gid"]] for call in server.calls()]
    server.close()
    print(json.dumps({
        "status": ended.returncode, "stdout": ended.stdout, "stderr": ended.stderr.replace(str(server.port), "PORT"),
        "calls": calls, "low": {name: sorted(ports) for name, ports in low.items()},
    }))


def table_shape(text):
    """The report without its figures, which are of each run."""
    return re.sub(r"\s+", " ", re.sub(r"\d+(\.\d+)?", "0", text))


def main():
    if sys.argv[1:2] == ["--inside"]:
        inside(sys.argv[2], sys.argv[3], sys.argv[4:])
        return 0
    defaults = [f"{HERE}/build/reference/release/nfspulse", f"{HERE}/build/nfspulse", f"{HERE}/harness/target/release/fakenfs"]
    reference, blood, fakenfs = [os.path.abspath(path) for path in sys.argv[1:] + defaults[len(sys.argv) - 1:]]
    if subprocess.run([*NAMESPACE, "true"], stderr=subprocess.DEVNULL).returncode != 0:
        print("this system does not let an ordinary user make a network of its own: nothing was tried")
        return 3

    passed, failed = 0, 0

    def check(holds, what):
        nonlocal passed, failed
        passed, failed = passed + bool(holds), failed + (not holds)
        print(f"  {'ok   ' if holds else 'FAIL '} {what}")

    for title, options in (("the port mapper is asked", []), ("the port mapper is asked, from reserved ports", ["--reserved-port"])):
        print(title)
        seen = {}
        for who, program in (("reference", reference), ("Blood", blood)):
            ended = subprocess.run([*NAMESPACE, sys.executable, "-I", os.path.abspath(__file__), "--inside", program, fakenfs, *options], stdout=subprocess.PIPE, text=True, timeout=60)
            if ended.returncode != 0:
                check(False, f"{who}: the run in its own network ended with {ended.returncode}")
                return 1
            run = seen[who] = json.loads(ended.stdout)
            kinds = [call[0] for call in run["calls"]]
            check(run["status"] == 0 and run["stderr"] == "", f"{who}: status {run['status']}, standard error {run['stderr']!r}")
            check(kinds[:3] == ["GETPORT", "MNT", "UMNT"], f"{who}: the server saw {', '.join(kinds[:3])} before anything else")
            check(sorted(kinds[3:]) == ["GETATTR"] * PROBES + ["NULL"] * PROBES, f"{who}: and then {kinds[3:].count('NULL')} NULL and {kinds[3:].count('GETATTR')} GETATTR")
            print(f"        {who}: reserved source ports towards the port mapper {run['low']['port mapper']}, towards MOUNT and NFS {run['low']['MOUNT and NFS']}")
            if options:
                check(len(run["low"]["MOUNT and NFS"]) == 2 and min(run["low"]["MOUNT and NFS"]) >= 512, f"{who}: the connections to MOUNT and to NFS left from two ports between 512 and 1023")
            else:
                check(not run["low"]["MOUNT and NFS"] and not run["low"]["port mapper"], f"{who}: no connection left from a port below 1024")
        ours, theirs = seen["Blood"], seen["reference"]
        check(sorted(map(str, ours["calls"])) == sorted(map(str, theirs["calls"])), "both servers saw the same calls with the same user and group")
        check(len(ours["low"]["port mapper"]) == len(theirs["low"]["port mapper"]), "both treat the connection to the port mapper alike")
        check(table_shape(ours["stdout"]) == table_shape(theirs["stdout"]), "both reports are the same but for their figures")

    print("a user who may not bind a port below 1024")
    if os.geteuid() == 0:
        print("  not tried: this is root")
    else:
        said = {}
        for who, program in (("reference", reference), ("Blood", blood)):
            server = FakeServer(fakenfs)
            ended = subprocess.run([program, "--port", str(server.port), "--mount-port", str(server.port), "--count", "3", "--export", "/export", "--reserved-port", ADDRESS], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=30)
            said[who] = (ended.returncode, ended.stdout, ended.stderr.replace(str(server.port), "PORT"), len(server.calls()))
            server.close()
        check(said["reference"] == said["Blood"], f"the same exit status, the same words, and no call: {said['Blood']}")
        if said["reference"] != said["Blood"]:
            print(f"        reference: {said['reference']}")

    print(f"\n{passed} checks passed, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
