#!/usr/bin/env python3
"""Shows what `TCP_USER_TIMEOUT` does for a run: a server that vanishes is noticed in time.

`src/sockopt_tests.blood` shows that the option is set on a real socket and holds the value it
was given. That says nothing about what the kernel does with it. This does, on loopback: two
of the reference's fake NFS servers run, and the packets that one of them sends are dropped by
a rule of the kernel's packet filter. Nothing tells the client: no reset, no end of the stream.
Its requests are no longer acknowledged, which is what a server that lost its power looks like.

    sudo -v && scripts/user-timeout-behaviour.py

It needs sudo for the rule, and is no part of any suite for that reason. The rule names the
loopback interface, one address of 127.0.0.0/8 and one port that was free, so it touches
nothing but the server that this script started. It is removed at the end, however the script
ends; if the script is killed outright, `sudo iptables -S INPUT | grep nfspulse-user-timeout`
shows what is left.

Two things are checked:

  1. The kernel, with two plain sockets. Both write to the server that has vanished. The one
     with the option is given up by the kernel about as soon as its timeout is over. The one
     without it still looks alive three timeouts later, which is the trouble the option is for.
  2. The program, with a probe every 50 ms and a timeout of 1 s. It says that the connection
     timed out about one timeout after the server vanished, tries again, and goes on probing
     once the server is back. The other server's endpoint loses nothing meanwhile.

Exit status 0 if both hold, 1 if not, 2 if the rule could not be made.
"""

import atexit
import json
import os
import random
import re
import signal
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROGRAM = os.path.join(HERE, "build", "nfspulse")
FAKEFARM = os.path.join(HERE, "harness", "target", "release", "fakefarm")
MARK = "nfspulse-user-timeout"
VANISHING = "127.0.0.2"
TCP_USER_TIMEOUT = 18
TIMEOUT_S = 1.0
# The kernel looks at the option when a retransmission is due, and the client notices at its
# next turn. So the connection ends at the timeout or a little after it, and never before.
EARLY_S = 0.05
LATE_S = 0.6


class Rule:
    """The rule that drops what the vanishing server sends. Made and removed with sudo."""

    def __init__(self, port):
        self.spec = ["INPUT", "-i", "lo", "-s", VANISHING, "-p", "tcp", "--sport", str(port), "-m", "comment", "--comment", MARK, "-j", "DROP"]
        self.made = False
        atexit.register(self.remove)

    def make(self):
        done = subprocess.run(["sudo", "-n", "iptables", "-I"] + self.spec, capture_output=True, text=True)
        if done.returncode != 0:
            print(f"cannot make the rule: {done.stderr.strip()}", file=sys.stderr)
            sys.exit(2)
        self.made = True
        return time.monotonic()

    def remove(self):
        if self.made:
            subprocess.run(["sudo", "-n", "iptables", "-D"] + self.spec, check=True)
            self.made = False


def start_farm():
    for _ in range(20):
        port = random.randint(20000, 32000)
        farm = subprocess.Popen([FAKEFARM, "--port", str(port), "--healthy", "2"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        line = farm.stdout.readline()
        if line.startswith("{"):
            return farm, json.loads(line)["port"]
        farm.wait()
    raise RuntimeError("no port was free for the servers in twenty tries")


def kernel(port, rule):
    """Two sockets to the server that vanishes, one with the option."""
    sockets = {}
    for name in ("with the option", "without it"):
        sockets[name] = socket.create_connection((VANISHING, port), timeout=5)
        sockets[name].setblocking(False)
    sockets["with the option"].setsockopt(socket.IPPROTO_TCP, TCP_USER_TIMEOUT, int(TIMEOUT_S * 1000))
    rule.make()
    began = time.monotonic()
    ended = {}
    for one in sockets.values():
        one.send(b"x")
    while time.monotonic() - began < 3 * TIMEOUT_S:
        for name, one in sockets.items():
            if name not in ended:
                try:
                    one.recv(1)
                    ended[name] = (time.monotonic() - began, "the end of the stream")
                except BlockingIOError:
                    pass
                except OSError as error:
                    ended[name] = (time.monotonic() - began, os.strerror(error.errno))
        time.sleep(0.005)
    rule.remove()
    for one in sockets.values():
        one.close()
    good = True
    if "with the option" not in ended:
        print(f"FAILED  the kernel: the socket with the option was still open {3 * TIMEOUT_S:.0f} s after its server vanished")
        good = False
    else:
        after, why = ended["with the option"]
        good = TIMEOUT_S - EARLY_S <= after <= TIMEOUT_S + LATE_S and "timed out" in why
        print(f"{'passed' if good else 'FAILED'}  the kernel: the socket with the option ({TIMEOUT_S * 1000:.0f} ms) ended after {after:.2f} s: {why}")
    control = "without it" not in ended
    print(f"{'passed' if control else 'FAILED'}  the kernel: the socket without it " + (f"still looked alive after {3 * TIMEOUT_S:.0f} s" if control else f"ended as well: {ended['without it']}"))
    return good and control


def program(port, rule):
    run = subprocess.Popen([PROGRAM, "--port", str(port), "--interval", "50", "--timeout", str(int(TIMEOUT_S * 1000)), "127.0.0.1", VANISHING],
                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    said = []

    def listen():
        for line in run.stderr:
            said.append((time.monotonic(), line.rstrip("\n")))

    listener = threading.Thread(target=listen, daemon=True)
    listener.start()
    time.sleep(1.5)
    quiet = list(said)
    vanished = rule.make()
    time.sleep(3.0)
    rule.remove()
    back = time.monotonic()
    # An attempt to connect takes as long as the timeout at most, and the wait before the next
    # is two seconds at the most after this few failures.
    time.sleep(5.0)
    run.send_signal(signal.SIGINT)
    summary = run.stdout.read()
    status = run.wait(timeout=10)
    listener.join(timeout=5)

    good = True

    def check(passed, text):
        nonlocal good
        good = good and passed
        print(f"{'passed' if passed else 'FAILED'}  the program: {text}")

    check(status == 0 and not quiet, f"exit status {status}, and nothing to say before the server vanished: {quiet}")
    check(all(line.startswith(f"{VANISHING}: ") for _, line in said), f"every note is about {VANISHING}")
    lost = [(at - vanished, line) for at, line in said if "reconnecting in" in line and "timed out" in line]
    check(bool(lost) and TIMEOUT_S - EARLY_S <= lost[0][0] <= TIMEOUT_S + LATE_S,
          f"{lost[0][0]:.2f} s after the server vanished it says '{lost[0][1]}'" if lost else f"it never says that the connection timed out: {[line for _, line in said]}")
    again = [at - back for at, line in said if line == f"{VANISHING}: connected"]
    check(bool(again) and again[0] > 0, f"connected again {again[0]:.2f} s after the server was back" if again else "it did not connect again")
    rows = [line.split() for line in summary.splitlines() if re.match(r"^  null ", line)]
    if len(rows) != 2:
        check(False, f"the summary has {len(rows)} null rows")
        return False
    (healthy, healthy_lost), (probes, probes_lost) = [(int(row[1]), int(row[2])) for row in rows]
    check(healthy_lost == 0 and healthy > 150, f"the other server's endpoint: {healthy} probes, {healthy_lost} lost")
    # Lost: what was due while the server was away and until the connection was back, and the
    # calls that were in flight when it vanished.
    away = (again[0] + back - vanished) / 0.05 if again else 0
    check(abs(probes_lost - away) <= 6 and probes - probes_lost > 50, f"the endpoint of the server that vanished: {probes} probes, {probes_lost} lost; {away:.0f} were due while it could not be reached")
    return good


def main():
    for needed in (PROGRAM, FAKEFARM):
        if not os.path.exists(needed):
            print(f"{needed} is missing: run scripts/build.sh and scripts/build-reference.sh first", file=sys.stderr)
            return 2
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    farm, port = start_farm()
    rule = Rule(port)
    try:
        good = kernel(port, rule)
        good = program(port, rule) and good
    finally:
        rule.remove()
        farm.stdin.close()
        farm.wait(timeout=10)
    return 0 if good else 1


if __name__ == "__main__":
    sys.exit(main())
