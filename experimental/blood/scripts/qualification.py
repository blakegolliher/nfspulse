#!/usr/bin/env python3
"""What a controlled host is, and what a run of the performance suite comes to.

Three kinds of results are kept apart:

  * correctness: counts, outcomes, what a server saw. It holds on any machine, however busy.
    If it fails, the suite fails, on any machine.
  * timing: how late, how fast, what was lost because something was late. It depends on the
    machine as much as on the program, so it decides something only on a controlled host.
  * qualification: every mandatory setting was measured, on a host that was controlled from
    the beginning of each run to its end, and everything asked for was met.

The exit statuses, here and in the scripts that use this (scripts/measure-reactor.py with
--suite, scripts/validate-performance.sh):

    0  qualified: everything mandatory was measured on a controlled host, and was met
    1  failed: correctness failed, on whatever host; or a limit was missed on a controlled
       host; or something that should have been measured was not
    3  pending: nothing failed that this host can decide, and it cannot decide the rest

A failure is never hidden behind a pending result: 1 goes before 3, and 3 before 0.

A controlled host gives this process at least four processors. That is counted from the
processors it may run on (its affinity) and the processor time it may use (the quota of its
control groups, and of every group above them), not from the number the machine has. During a
run nobody else uses more than a twentieth of one processor, the host of a virtual machine
takes next to nothing from it, no quota holds it back, and its processors stay the same. What
was true before a run says nothing about the run, so all of it is looked at again afterwards.

    scripts/qualification.py --check                 # 0 if this host is fit, 3 and the reasons if not
    scripts/qualification.py --watch COMMAND...      # runs a command, and judges its status by the host
    scripts/qualification.py --combine STATUS...     # the status of several steps together
    scripts/qualification.py --self-test

--watch is for a command with statuses of its own: 0 all held, 4 correctness held and only
timing did not. 0 becomes 3 if the host was not controlled for the whole run; 4 becomes 1 on a
controlled host and 3 on any other; 3 stays; everything else is 1.

Not looked at: whether two processors are two threads of one core, and how the host of a
virtual machine shares out its own. Who runs the suite has to know that.
"""

import os
import subprocess
import sys
import time

QUALIFIED, FAILED, PENDING = 0, 1, 3
# The status of a command of the suite whose exact checks held and whose timing checks did not.
ONLY_TIMING = 4

PROCESSORS = 4
# The share of one processor that programs outside the run may use during it.
BUSY_SHARE = 0.05
# The share of a run's time for which the host of a virtual machine may take a processor away.
STOLEN_SHARE = 0.01
# The load average of the last minute above which a run is not even begun.
IDLE_LOAD = 0.5
# How much of their processors the fake servers may use. Above it they are what is measured.
SERVERS_SHARE = 0.8
TICK = os.sysconf("SC_CLK_TCK")
GROUPS = "/sys/fs/cgroup"


def quota_of(text):
    """The processors that a line of cpu.max allows: "max 100000" is no limit (None)."""
    limit, period = text.split()
    return None if limit == "max" else int(limit) / int(period)


def groups_of(text, root=GROUPS):
    """The directories of the control groups (version 2) of a process, from the text of
    /proc/self/cgroup, and of every group above them: a limit holds for everything below."""
    found = []
    for line in text.splitlines():
        number, _, path = line.split(":", 2)
        if number != "0":
            continue
        parts = [part for part in path.split("/") if part]
        for length in range(len(parts), -1, -1):
            found.append(os.path.join(root, *parts[:length]))
    return found


def read_text(path):
    try:
        with open(path) as file:
            return file.read()
    except OSError:
        return None


class Host:
    """This host as this process sees it at one moment."""

    def __init__(self, affinity, quota, load, throttled):
        self.affinity = frozenset(affinity)
        self.quota = quota
        self.load = load
        self.throttled = throttled

    @staticmethod
    def now():
        quotas, throttled = [], 0
        for group in groups_of(read_text("/proc/self/cgroup") or ""):
            limit = read_text(os.path.join(group, "cpu.max"))
            if limit:
                quotas.append(quota_of(limit))
            for line in (read_text(os.path.join(group, "cpu.stat")) or "").splitlines():
                if line.startswith("nr_throttled "):
                    throttled += int(line.split()[1])
        limits = [quota for quota in quotas if quota is not None]
        return Host(os.sched_getaffinity(0), min(limits) if limits else None, os.getloadavg()[0], throttled)

    def processors(self):
        """The processors' worth of time that this process and its children can have."""
        return len(self.affinity) if self.quota is None else min(len(self.affinity), self.quota)

    def unfit(self):
        """Why this host cannot decide a timing limit. Empty if it can."""
        if self.processors() >= PROCESSORS:
            return []
        by = "" if self.quota is None or self.quota >= len(self.affinity) else ", by the quota of a control group"
        return [f"this process can have {self.processors():g} processors{by}, and {PROCESSORS} are asked for"]


def machine_times():
    """Seconds of user and system code of the whole machine, and seconds taken by its host."""
    with open("/proc/stat") as file:
        user, nice, system, _idle, _iowait, _irq, _softirq, stolen = (int(word) for word in file.readline().split()[1:9])
    return (user + nice + system) / TICK, stolen / TICK


def unfit_during(before, after, elapsed, others, stolen):
    """Why a run of `elapsed` seconds decides no timing limit, from the host before and after
    it, the processor time that others used meanwhile, and what the host of this machine took.
    Empty if it was controlled throughout."""
    reasons = before.unfit()
    if not reasons:
        reasons = after.unfit()
    if before.affinity != after.affinity:
        reasons.append("the processors that this process may use changed during the run")
    if after.throttled > before.throttled:
        reasons.append("a quota held this process back during the run")
    if elapsed <= 0:
        reasons.append("the run took no time")
        return reasons
    if others / elapsed > BUSY_SHARE:
        reasons.append(f"other programs used {100 * others / elapsed:.0f} % of a processor during the run")
    if stolen / elapsed > STOLEN_SHARE:
        reasons.append(f"the host of this machine took a processor away for {100 * stolen / elapsed:.1f} % of the run")
    return reasons


def combine(statuses):
    """The status of several steps together. No step at all qualifies nothing."""
    statuses = list(statuses)
    if any(status not in (QUALIFIED, PENDING) for status in statuses):
        return FAILED
    if not statuses or PENDING in statuses:
        return PENDING
    return QUALIFIED


def judged_by_host(status, reasons):
    """What the status of a watched command comes to, given why the host was not controlled."""
    if status == QUALIFIED:
        return PENDING if reasons else QUALIFIED
    if status == ONLY_TIMING:
        return PENDING if reasons else FAILED
    return PENDING if status == PENDING else FAILED


def words(status):
    return {QUALIFIED: "qualified", FAILED: "FAILED", PENDING: "PENDING"}[status]


def watch(command):
    before = Host.now()
    busy, stolen = machine_times()
    began, mine = time.monotonic(), sum(os.times()[:4])
    done = subprocess.run(command)
    elapsed = time.monotonic() - began
    busy_after, stolen_after = machine_times()
    # The time of the command and of everything it started and waited for.
    others = max(0.0, busy_after - busy - (sum(os.times()[:4]) - mine))
    reasons = unfit_during(before, Host.now(), elapsed, others, stolen_after - stolen)
    status = judged_by_host(done.returncode, reasons)
    for reason in reasons:
        print(f"not a controlled host: {reason}")
    print(f"the command ended with status {done.returncode}: {words(status)}")
    return status


def check():
    host = Host.now()
    reasons = host.unfit()
    if host.load > IDLE_LOAD:
        reasons.append(f"the load average of the last minute is {host.load:.2f}: this host is not idle")
    for reason in reasons:
        print(reason)
    return PENDING if reasons else QUALIFIED


def self_test():
    """Says of each made-up case whether it was judged as it should be."""
    wrong = 0

    def expect(name, got, wanted):
        nonlocal wrong
        if got != wanted:
            wrong += 1
        print(f"  {'ok   ' if got == wanted else 'WRONG'} {name}" + ("" if got == wanted else f": {got!r}, expected {wanted!r}"))

    def host(processors=8, quota=None, load=0.0, throttled=0, first=0):
        return Host(range(first, first + processors), quota, load, throttled)

    expect("cpu.max without a limit", quota_of("max 100000\n"), None)
    expect("cpu.max of two and a half processors", quota_of("250000 100000\n"), 2.5)
    expect("the groups above a group count too", groups_of("0::/user.slice/a.scope\n", "/g"), ["/g/user.slice/a.scope", "/g/user.slice", "/g"])
    expect("a group of version 1 is passed over", groups_of("3:cpu:/x\n0::/\n", "/g"), ["/g"])

    expect("eight processors are enough", host().unfit(), [])
    expect("four are enough", host(4).unfit(), [])
    expect("three are not", len(host(3).unfit()), 1)
    expect("a quota of two on eight processors is not enough", len(host(8, 2.0).unfit()), 1)
    expect("a quota of six on eight processors is", host(8, 6.0).unfit(), [])
    expect("a quota above the affinity does not add to it", host(2, 6.0).processors(), 2)

    def during(before=None, after=None, elapsed=20.0, others=0.0, stolen=0.0):
        return unfit_during(before or host(), after or host(), elapsed, others, stolen)

    expect("a quiet run is controlled", during(), [])
    expect("a twentieth of a processor for others is allowed", during(others=1.0), [])
    expect("more is not", len(during(others=1.1)), 1)
    expect("a hundredth taken by the machine's host is allowed", during(stolen=0.2), [])
    expect("more is not", len(during(stolen=0.3)), 1)
    expect("a host that lost processors during the run", len(during(after=host(2))), 2)
    expect("other processors than before", len(during(after=host(first=4))), 1)
    expect("a run that a quota held back", len(during(after=host(throttled=3))), 1)
    expect("held back before the run only", during(before=host(throttled=3), after=host(throttled=3)), [])

    expect("all steps qualified", combine([0, 0]), QUALIFIED)
    expect("one step pending", combine([0, 3]), PENDING)
    expect("one step failed", combine([0, 1]), FAILED)
    expect("a failure beside a pending step is a failure", combine([3, 1, 0]), FAILED)
    expect("a step that could not be run is a failure", combine([0, 127]), FAILED)
    expect("a step that a signal ended is a failure", combine([-9, 3]), FAILED)
    expect("no step qualifies nothing", combine([]), PENDING)

    expect("all held on a controlled host", judged_by_host(0, []), QUALIFIED)
    expect("all held elsewhere", judged_by_host(0, ["busy"]), PENDING)
    expect("only timing missed on a controlled host", judged_by_host(4, []), FAILED)
    expect("only timing missed elsewhere", judged_by_host(4, ["busy"]), PENDING)
    expect("correctness failed on a controlled host", judged_by_host(1, []), FAILED)
    expect("correctness failed elsewhere", judged_by_host(1, ["busy"]), FAILED)
    expect("a command that could not say stays pending", judged_by_host(3, []), PENDING)
    print("every case was judged as it should be" if not wrong else f"{wrong} cases were judged WRONGLY")
    return 1 if wrong else 0


def main():
    arguments = sys.argv[1:]
    if arguments == ["--check"]:
        return check()
    if arguments == ["--self-test"]:
        return self_test()
    if arguments[:1] == ["--watch"] and len(arguments) > 1:
        return watch(arguments[1:])
    if arguments[:1] == ["--combine"]:
        status = combine(int(word) for word in arguments[1:])
        print(words(status))
        return status
    print("usage: qualification.py --check | --watch COMMAND... | --combine STATUS... | --self-test", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
