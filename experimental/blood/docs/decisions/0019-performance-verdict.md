# 0019. A performance run is qualified, failed or pending, and its exit status says which

State: accepted by the implementer in phase A2.1, after the review of phase A2 found that a
missed target and a run on an unfit host could both end with success.

## Problem

`scripts/validate-performance.sh` and `scripts/measure-reactor.py` printed what they found and
ended with 0 when nothing exact had failed. A missed target, a figure that was not measured and
a host that could decide nothing looked the same to whatever called them. Three things are
easily mixed up here:

- **deterministic correctness**: every slot has one outcome, and the servers' logs agree. It
  holds on any machine, and a failure is a failure on any machine;
- **environmental timing**: a limit in milliseconds that a correct program misses on a machine
  that gives the processor to something else;
- **controlled-host qualification**: the same limits on a machine where missing them can only
  be the program's fault.

## Relevant Rust implementation

None. The reference has no performance suite.

## Blood-native alternatives

The suite is Python and shell around two programs, and stays that way: it measures both from
outside, and a Blood program that measured itself would share its own faults.

1. Two results, and a sentence when the host is unfit. This was phase A2. Nobody's script
   reads a sentence.
2. Refuse to run on an unfit host. Preliminary figures are useful, and would be lost.
3. **Three results with three exit statuses**, made in one place and passed on by everything
   around it.

## Selected approach

Alternative 3, `scripts/qualification.py`.

| Status | Result | When |
| ---: | --- | --- |
| 0 | Qualified | Every mandatory criterion was measured on a controlled host, and was met |
| 1 | Failed | An exact check failed, on any host; or a limit was missed on a controlled host; or a mandatory figure is missing, on any host |
| 3 | Pending | Nothing failed that this host can decide, and the host is not controlled |

When results are combined, a failure outweighs a pending result, and that outweighs a
qualified one. Inside the suite a fourth status, 4, says that only limits in time were missed.
`qualification.py` turns it into 1 or 3 by the host.

**A controlled host** has, all at once:

- four processors that this process may use. What counts is the smallest of its affinity
  (`sched_getaffinity`) and the CPU quota of every control group above it, and not the number
  that the system reports;
- a load of at most 0.5 before the start;
- during the measurement: other programs at no more than 5 % of a processor, at most 1 % of the
  time taken by a hypervisor, no throttling by a control group, and fake servers that had
  processor time to spare.

It is looked at before the suite and again for every run, over the time of that run. A host
that was idle at first and busy later qualifies nothing.

**The criteria of phase A2**, each for the runs it applies to: every slot accounted for and no
healthy endpoint with an unintended loss; the client's lateness at the 99th percentile at most
1 ms; the highest latency of a quick reply at most 5 ms; and the client keeping up with the
timetable. They are mandatory for 100 and 256 endpoints at the default interval. 10,000 probes
a second is a stretch target: it is judged and reported, and does not decide the result.
32,000 a second is described and not judged.

**A connection that the kernel gave up is a matter of time.** A healthy server should see one
connection for the probes, and one for each handshake. One more is an exact failure, unless the
program's own notes say that the system timed the connection out. That is `TCP_USER_TIMEOUT` at work,
and on a machine without a processor to spare it happens to the reference as often. It then counts
like a missed limit: nothing on an unfit host, a failure on a controlled one.

**What is missing is not passed over.** If the instrumented build does not report the lateness,
the criterion says "NOT MEASURED" and the run has failed. An endpoint that should have
answered and has no latency at all counts with every one of its losses, where it used to drop
out of the sum.

## Reasoning

An exit status is the one result that every caller reads. Failing on a missing figure is
right also on an unfit host, because no better host would have supplied it.

## Tradeoffs

- On the development machine the suite can now only end with 1 or 3.
- The thresholds for a controlled host are choices. They are constants at the top of
  `qualification.py`.

## Evidence

- `qualification.py --self-test`, `measure-reactor.py --self-test` and
  `validate-performance.sh --self-test`, all part of `scripts/validate.sh`: passing, failing,
  pending and missing measurements, a host that becomes unfit during a run, an affinity and a
  quota smaller than the machine.
- Fourteen faults were planted in the three scripts, among them each one that the review had
  found. The self-tests caught all fourteen.
- The rule for lost connections came from a run that it had judged wrongly. In ten repetitions, five
  with each program, the kernel's count of connections timed out was the number lost
  ([validation-a2.md](../validation-a2.md), section 3).
- It has already refused a run for cause: the first real one used an instrumented build from
  before the lateness was reported, and ended with "NOT MEASURED" and 1.

## Known limitations

- No run has ended with 0 yet, because no controlled host was available. That path is tested
  with made-up figures only.
- Interrupts and a busy neighbour on the same physical processor are seen only through what
  they do to the figures, or as stolen time if the hypervisor reports it.

## Conditions to revisit

When a controlled host is there: the first run on it should be looked at line by line and not
only by its status.
