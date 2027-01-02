#!/usr/bin/env python3
"""Compares what the two programs print for command lines that end before any probe is sent.

Each command line below is given to the Rust reference and to the Blood build. Standard output,
standard error and the exit status must be the same, byte for byte, unless the command line is
in KNOWN_DIFFERENCES, where the exit status must still be the same and the reason is written
down. A known difference that has gone away fails the run too, so the list cannot go stale.

    scripts/compare-cli.py [REFERENCE [BLOOD]]

Without arguments the programs are build/reference/release/nfspulse and build/nfspulse.
Exit status 0 if everything is as expected, 1 if not.
"""

import os
import subprocess
import sys

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# No command line here names a server that exists: each must be refused, ask for help or the
# version, or fail to resolve its target. The time limit is for the day one of them is accepted by mistake.
TIME_LIMIT_SECONDS = 10

COMMAND_LINES = [
    [],
    ["--help"],
    ["-h"],
    ["--version"],
    ["-V"],
    ["--help", "--count", "3"],
    ["--bogus", "x"],
    ["-x", "y"],
    ["--interval", "0", "x"],
    ["--interval", "1001", "x"],
    ["--interval", "abc", "x"],
    ["--interval=1.5", "x"],
    ["--interval", "", "x"],
    ["--interval"],
    ["--timeout", "0", "x"],
    ["--timeout", "60001", "x"],
    ["--timeout=-5", "x"],
    ["--count", "0", "x"],
    ["--count", "abc", "x"],
    ["--count", "", "x"],
    ["--count=-1", "x"],
    ["--count", "99999999999999999999", "x"],
    ["--count"],
    ["--port", "70000", "x"],
    ["--port", "abc", "x"],
    ["--port=-1", "x"],
    ["--export"],
    ["--export", "", "y"],
    ["--export=", "y"],
    # MOUNT takes a path of at most 1024 bytes. The text that is refused counts bytes, not letters.
    ["--export", "x" * 1025, "y"],
    ["--export", "\u00e9" * 513, "y"],
    ["--export", "/a", "--export", "/b", "y"],
    # Accepted as they are, so that the run ends at the name that does not exist.
    ["--count", "1", "--export", "/", "no-such-host.invalid"],
    ["--count", "1", "--export", "x" * 1024, "no-such-host.invalid"],
    ["--count", "1", "--export", "/a b", "--mount-port", "65535", "--reserved-port", "no-such-host.invalid"],
    ["--mount-port", "0", "--export", "/x", "y"],
    ["--mount-port", "65536", "--export", "/x", "y"],
    ["--count", "1", "--count", "2", "x"],
    ["--json", "--json", "x"],
    ["--reserved-port", "x", "--reserved-port"],
    # A name that cannot exist (RFC 6761): the run ends at start-up with status 1.
    ["--count", "1", "no-such-host.invalid"],
    # Several targets, of which one does not resolve: nothing is probed, also not the targets
    # before it, and the message names the first that failed.
    ["--count", "1", "127.0.0.1", "no-such-host.invalid"],
    ["--count", "1", "127.0.0.1", "127.0.0.1", "no-such-host.invalid"],
    ["--count", "1", "no-such-host.invalid", "also-no-such-host.invalid"],
    ["--count", "1", "no-such-host.invalid", "no-such-host.invalid"],
    # What is no address and no name either.
    ["--count", "1", "[::1"],
    ["--count", "1", "[::1]:2049", "no-such-host.invalid"],
    ["--port", "-1", "x"],
    ["--mount-port", "5", "y"],
    ["--count", "3"],
]

# Command line -> why the text differs. docs/compatibility.md says the same at more length.
KNOWN_DIFFERENCES = {
    ("--port", "-1", "x"):
        "the reference takes '-1' for an option that does not exist; Blood's cli takes it for the value of --port and refuses it as out of range",
    ("--mount-port", "5", "y"):
        "the reference lists --export as a missing argument, with a usage line that repeats what was typed; Blood's cli says that --mount-port requires --export",
    ("--count", "3"):
        "the reference's usage line repeats the options that were typed (nfspulse --count <N> <TARGET>...); Blood's shows only the missing target",
}


def answer(program, arguments):
    try:
        run = subprocess.run([program, *arguments], stdin=subprocess.DEVNULL, capture_output=True, timeout=TIME_LIMIT_SECONDS)
    except subprocess.TimeoutExpired:
        return ("<no end within the time limit>", "", -1)
    return (run.stdout.decode(errors="replace"), run.stderr.decode(errors="replace"), run.returncode)


def shorten(argument):
    """An argument as the report shows it: quoted if it must be, and cut if it is long."""
    if len(argument) > 40:
        argument = f"{argument[:8]}...({len(argument.encode())} bytes)"
    return repr(argument) if argument == "" or " " in argument else argument


def main():
    reference = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "build/reference/release/nfspulse")
    blood = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "build/nfspulse")
    for program in (reference, blood):
        if not os.access(program, os.X_OK):
            print(f"{program} is not there; build it first (see README.md)", file=sys.stderr)
            return 1

    same = expected_differences = failures = 0
    for arguments in COMMAND_LINES:
        shown = " ".join(shorten(a) for a in arguments) or "(no arguments)"
        ours, theirs = answer(blood, arguments), answer(reference, arguments)
        reason = KNOWN_DIFFERENCES.get(tuple(arguments))
        if ours == theirs:
            if reason is None:
                same += 1
                print(f"same       {shown}")
            else:
                failures += 1
                print(f"FAIL       {shown}: listed as a known difference, but the two now agree; take it off the list")
        elif reason is not None and ours[2] == theirs[2]:
            expected_differences += 1
            print(f"known      {shown}: same exit status {ours[2]}, different words: {reason}")
        else:
            failures += 1
            print(f"FAIL       {shown}")
            for name, a, b in (("stdout", theirs[0], ours[0]), ("stderr", theirs[1], ours[1]), ("status", theirs[2], ours[2])):
                if a != b:
                    print(f"  {name} of the reference: {a!r}")
                    print(f"  {name} of the Blood build: {b!r}")

    print(f"\n{len(COMMAND_LINES)} command lines: {same} the same, {expected_differences} known differences, {failures} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
