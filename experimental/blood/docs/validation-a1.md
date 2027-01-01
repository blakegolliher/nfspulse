# Validation record: phase A1

Phase A1 builds the multi-endpoint NULL probe on one reactor and shows what it does: in
tests on the simulated host, against the reference on real sockets, and under a check of the
tests themselves. This document is the record of that, with the exact commands and what they
printed. The decision the phase was for is
[decisions/0008](decisions/0008-concurrency-model.md); the resource model is
[decisions/0014](decisions/0014-resource-policy.md) and [capacity.md](capacity.md).

- Date: 2026-12-31 and the night that followed.
- Starts from commit `c333eed525ce1f8530fe11ee780aa630b7c84500` (phase A0, accepted by the
  independent review for progression).
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1),
  unchanged. `git diff --stat 49cb3c1 -- . ':!experimental/blood'` from the repository root
  prints nothing.
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs.
- **The machine is not a measuring machine.** The process that held one processor during
  phase A0 is gone, so the tests and the comparisons ran without that load. The
  measurements of section 4 are a different matter: the fake servers run on the same two
  processors as the program they serve, the terminal program of the session that ran them
  used about 4 % of a processor throughout, and other short-lived programs ran on the
  machine in some runs. Every timing figure here is provisional, for both programs alike.

Commands are run from `experimental/blood/` unless a line says otherwise. The whole output of
each step is kept in `build/validation/` (not in git).

## What was found, in short

| | Subject | Finding |
| --- | --- | --- |
| 1 | Independence of endpoints | Holds in every deterministic test: a healthy endpoint's samples beside a silent, unreachable, disconnecting or malformed neighbour are its samples beside a healthy one, to the nanosecond |
| 2 | Fairness | What one endpoint may do in a turn is bounded (4 writes, 256 slots, one read), and tested with a thousand replies at once, a backlog on every endpoint and a hundred thousand overdue slots |
| 3 | Follow-up 1 of the review: accounting after a failed write | **The difference from the reference was real** and is removed, with two tests that fail for the old behaviour |
| 4 | Follow-up 2: the ledger's capacity | Established anew for the reactor: `3q + 3 + 4` calls, `6q + 6 + 4` with a second timetable. A budget of 1 GiB that refuses a run and never drops a probe. **The refusal is a difference from the reference** that needs the owner's word |
| 5 | Follow-up 3: the life of an XID | XIDs go on across reconnection; the XID of a request that was not written is not used again. The rest is for phase A2 |
| 6 | Follow-up 4: deadlines and receive times | Kept, and now tested through the reactor, including that a reply's time is that of its read and not of its decoding |
| 7 | The watchdog | Rebuilt for the reactor: it asks whether a turn did anything. Its limit was not raised |
| 8 | A check of the new tests | **The first run found 17 defects that no test caught** (12 survived, 5 made a run hang), and **the complete run at the end found 3 more**. Each has a test now, and the hangs led to a contract in the reactor that ends a run which would spin |
| 9 | Accounting on real sockets | Both programs report the same totals beside silent, closing and unreachable servers, and neither loses a probe of a healthy endpoint |
| 10 | Processor time and memory | The Blood build used less of both than the reference in every one of 52 settings. Provisional |
| 11 | Keeping the timetable | At 10,000 probes a second or fewer no run of either program missed or delayed a slot. **At 32,000 a second the reactor falls behind on this machine where the reference mostly does not**, unless it has a processor to itself. Provisional, and the reason the decision stays open |
| 12 | The measuring script | **Its first version had two errors**, found before any figure was used; and the first full set of runs was made while other work went on, so it was made again |

Four of the twelve are admissions: a real difference from the reference in the accounting
(3), gaps in the tests this phase wrote (8), a weakness of the chosen design that the
measurements show (11), and errors in the measuring itself (12).

What changed in the program (`src/` without the tests): three new modules, `endpoint.blood`,
`reactor.blood` and `capacity.blood`, and a small instrumented entry point, `bench.blood`;
`prober.blood` and `headless.blood` now drive the reactor, and `headless.blood` takes
several targets and makes the resource check; `flights.blood` gives its ring back when it
is empty; `summary.blood` prints a table for each endpoint; `schedule.blood` and
`rpc.blood` have small additions. The loop of milestone 1 is gone.

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | passed; `build/nfspulse --version` prints `nfspulse 0.1.1`; also builds `build/nfspulse-bench` |
| Blood tests | `scripts/test.sh` | 259 of 259 passed, run afresh; 8 property tests on 200 more seeds passed; 259 of 259 passed as an optimized build |
| Reference build | `scripts/build-reference.sh` | passed; `nfspulse 0.1.1` |
| Rust baseline tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 425 unit tests and 36 end-to-end tests passed |
| Protocol vectors current | `scripts/check-reference-vectors.sh` | `src/reference_vectors_tests.blood is current` |
| The ledger's size limit, by exhaustive search | `scripts/ring-bound-search.py` | 24 of 24 small settings gave the expected figure: 16 with one timetable, 8 with two |
| Command-line comparison | `scripts/compare-cli.py` | 42 command lines: 39 the same, 3 known differences, 0 failures |
| Self-test of the timing checks | `scripts/compare-probe.py --self-test` | 17 of 17 made-up cases judged as they should be |
| Probe comparison | `scripts/compare-probe.py --runs 3` | run twice. Each time: 540 checks, **2 failed, one for each program**, both the same check in the same scenario. See section 4.6 |
| All of the above in one run | `scripts/validate.sh` | every step passed but the probe comparison (`build/validation/validate-a1-first-run.log`). It ran before the last three tests were written, with 256 tests; `scripts/test.sh` was run again after them, and nothing but tests changed in between |
| Mutation check | `scripts/mutation-check.py` | 180 planted defects: 180 caught, 0 survived, 0 hung (after 20 gaps in the tests were closed; see section 6) |
| Measurements | `scripts/measure-reactor.py` and the variants of section 4 | ran to the end; the slot checks failed in the runs section 4 names |

## 1. The reactor's tests

`src/reactor_tests.blood` has 34 tests. Each runs the whole reactor against simulated
servers that follow a script, on a virtual clock that moves only while the reactor waits.
The expectations are exact: a sample is compared with the slot, the send time and the
latency worked out by hand, and a counted run must give every slot one outcome.
[milestones.md](milestones.md) lists the test for each of the eleven situations the brief
names, and for each rule of fairness.

Independence is an equality. For a faulty neighbour of each kind the test plays the run
twice, once beside a healthy server and once beside the faulty one, and asserts that the
healthy endpoint's samples and the arrival times at its server are the same in both.

Tests added after the first mutation run (section 6), each for a defect that had gone
unnoticed:

- a reply's latency ends at the read that took it, not when it is decoded after the reads of
  the other endpoints;
- what a server had sent of a reply when it hung up does not reach into the next connection;
- an event of the connection before, while the next one is being opened, does not pass for
  the answer to the attempt; an event for an endpoint that does not exist is counted and
  dropped;
- an endpoint that is finished gives its connection back at once, while the others go on;
- the endpoint a turn begins with changes from turn to turn;
- connecting before a run waits for the slowest server, and no longer;
- slots that are overdue when an attempt to connect begins, or fails, are lost with it and
  are not late sends;
- in `prober_tests.blood`: a read that fails ends the connection with the system's reason;
  a read that finds nothing after all, or is interrupted, is tried again and loses nothing.

And three after the complete run at the end, which section 6 describes: a machine without a
poller, two endpoints that repeat their sentences, and a need of the budget exactly.

## 2. The follow-ups of the review of phase A0

**1. Accounting after a failed write.** The review was right: the loop of milestone 1 took
a fresh clock reading for the slots left over after a failed write, and the reference judges
them by the reading the batch began with. The reactor keeps one reading for a batch, when a
write fails in the middle and when the batch is spread over several turns. Two tests in
`prober_tests.blood` construct the case the review describes (several slots due, the client
held up between the reading and a write, the write fails, the remaining slots cross the
timeout meanwhile) and fail when the engine takes a fresh reading: "after a write fails in
the middle of a batch, the rest of the batch is judged by the batch's clock reading" and "a
batch that takes several turns is judged by the clock reading it began with". Slots that
come due while a connection is being attempted are lost and are not late sends, as in the
reference; three tests in `reactor_tests.blood` hold that.

**2. The ledger's capacity.** Section 3.

**3. The life of an XID.** An endpoint has one counter for its whole run. A reconnection
does not reset it, and a request that could not be written, or was written in part, uses up
its XID. Tests: "the XIDs go on across a reconnect that falls on their wrap" and "a server
that has stopped reading loses its connection at each call, and no XID is used twice". Not
yet tested, and proposed for phase A2: a wrap together with duplicate replies, and the
ledger's growth across reconnections.

**4. Deadlines and receive times.** The rules are those of milestone 1 and the tests of
milestone 1 now run through the reactor: the send time is read just before the write, the
receive time just after the read, every record of one read gets that one time, and a reply
read at its deadline exactly counts. The reactor reads from every ready socket before it
decodes anything; the time of a reply is the time of its read.

## 3. The ledger's bound for the reactor

The bound of phase A0 (four timeouts' worth of calls) belonged to a loop that is gone. For
the reactor's turn:

- `scripts/ring-bound-search.py` models a turn (at most `B` writes for an endpoint, then the
  calls past their deadline are given up) and visits every state that any placement of
  stalls, lost connections and unsent slots can reach. It does that for 16 small settings with one timetable and 8 with two, and all 24 gave the
  expected figure.
- The most it finds with one timetable is `q + 1 + ceil(2 * timeout / interval) +
  min(B, q + 1)`, which is at most `3q + 3 + B`. With two timetables on a connection it
  finds no more than `6q + 6 + B`.
- `prober_tests.blood` drives the worst placement for a probe every 10 ms with 59 ms to be
  answered through the real reactor on the simulated host: 22 calls in the ledger, which is
  `3q + 3 + B` exactly, and each of them lost once.
- `flights_tests.blood` holds the same bound for the ring alone, with a property test over
  random stalls and replies.

The budget, the table for 1 to 256 endpoints and the measured memory are in
[capacity.md](capacity.md). The sentence the program prints when it refuses a run is quoted
there from a real run.

## 4. Measurements

`scripts/measure-reactor.py` runs both programs against the same fake servers
(`harness/src/bin/fakefarm.rs`: the reference's own test server, one on each of
`127.0.0.1`, `127.0.0.2` and so on) and records for each run the summary's counts, the
processor time the kernel charged the program, the most resident memory it had, and from
the servers the arrival time of every call. From the arrivals it checks **every slot**: each
server must have seen one call for each slot, in order, and none more than half the
timeout behind its slot. A statistical summary cannot hide a missed slot from that check.
For the Blood build it also records the reactor's own counts from the instrumented build.

The matrix is 1, 8, 32 and 100 endpoints; a probe every 1, 10, 100 and 1000 ms; healthy
servers, servers that answer after 2 ms, and silent servers; and four settings that mix
healthy, silent, closing and unreachable endpoints. 52 settings, 5 s of probes each, a
timeout of 500 ms.

| Runs | Command | Output in `build/validation/` |
| --- | --- | --- |
| The matrix | `scripts/measure-reactor.py --json FILE` | `measure-reactor-a1.txt` |
| The client alone on one processor, the servers on the other | the same with `--pin --only -1ms`, and with `--pin --only -10ms` | `measure-reactor-a1-pinned-1ms.txt`, `-pinned-10ms.txt` |
| Each program as 2 and as 4 processes | the same with `--split 2` and `--split 4`, `--only` each of the three settings with 32 endpoints at 1 ms | `measure-split-2-*.txt`, `measure-split-4-*.txt` |
| Long timeouts, for memory | `--timeout 60000 --seconds 65 --only` each of `1-silent-1ms`, `8-silent-1ms`, `32-silent-1ms`, `100-silent-10ms` | `measure-memory-*.txt` |

The matrix and the two pinned sets were run twice. The first time, other work of this phase
went on at the machine between the runs. The second time nothing else was started until the
runs had ended; the files with `-run1` in their names are the first. The figures below are
of the second unless they say otherwise, and where the two disagree, both are given.

### 4.1 Accounting

In the four mixed settings both programs report the same totals in both runs, and neither
loses a probe of a healthy endpoint:

| Setting | Probes | Lost, reference | Lost, Blood | Lost at healthy endpoints, both |
| --- | ---: | ---: | ---: | ---: |
| 8 endpoints, 10 ms | 4,000 | 1,830 | 1,830 | 0 |
| 32 endpoints, 10 ms | 16,000 | 5,660 | 5,660 | 0 |
| 8 endpoints, 100 ms | 400 | 128 | 128 | 0 |
| 32 endpoints, 100 ms | 1,600 | 456 | 456 | 0 |

### 4.2 Processor time and memory

The Blood build used less processor time than the reference in all 52 settings, in both
runs. Some of them, from the second run (percent of one processor, and MiB of resident
memory at the most):

| Setting | Processor, reference | Processor, Blood | Memory, reference | Memory, Blood |
| --- | ---: | ---: | ---: | ---: |
| 1 endpoint, 1 ms | 7.9 % | 6.4 % | 5.9 | 2.5 |
| 8 endpoints, 1 ms | 36.8 % | 22.0 % | 9.8 | 3.0 |
| 32 endpoints, 10 ms | 21.7 % | 13.4 % | 26.2 | 2.8 |
| 100 endpoints, 10 ms | 44.3 % | 23.5 % | 59.5 | 3.5 |
| 100 endpoints, 100 ms | 12.3 % | 8.8 % | 61.0 | 3.0 |
| 100 endpoints, 1000 ms | 5.3 % | 2.1 % | 59.0 | 3.0 |
| 32 endpoints mixed, 10 ms | 17.1 % | 10.6 % | 26.1 | 2.8 |

The reference's memory differed between the two runs of the same setting by about 2 MiB
with one endpoint and by up to 12 MiB with a hundred; the Blood build's by 0.4 MiB at the
most. The reason was not looked for.

### 4.3 Keeping the timetable

The slot check passed for both programs in every run at 10,000 probes a second or fewer:
all settings with 1 and 8 endpoints, and all settings with 32 and 100 endpoints at 10 ms,
100 ms and 1000 ms, in both runs of the matrix and in the pinned runs.

Late sends (a probe written more than 1 ms after its slot), as each program counts its own,
in the second run:

| Setting | Reference | Blood |
| --- | ---: | ---: |
| 8 healthy, 1 ms | 5.09 % | 1.97 % |
| 8 delayed, 1 ms | 4.41 % | 7.53 % |
| 32 healthy, 10 ms | 7.38 % | 4.40 % |
| 100 healthy, 10 ms | 26.84 % | 11.77 % |
| 100 delayed, 10 ms | 18.77 % | 15.84 % |
| 100 healthy, 10 ms, first run | 12.55 % | 19.41 % |

Neither program is better at this in every setting, and the two runs do not agree on which
is better at 100 endpoints. With a probe every second a run has five probes for an
endpoint, and beside servers that answer both programs report two to four of the five late
with one endpoint: this machine wakes a thread that has slept for a second more than a
millisecond late about as often as not.

### 4.4 32,000 probes a second

32 endpoints at 1 ms, each of the three kinds of server, two runs each way. "Behind" is how
long after its slot a call reached its server, at the median of the run; "failed" says the
slot check failed.

| | Reference | Blood |
| --- | --- | --- |
| Both programs free to use both processors, first run | healthy 0.31 ms, failed (one call 543 ms behind); delayed 0.38 ms; silent 0.33 ms | healthy 0.21 ms, failed; delayed 992 ms, failed, 20,250 lost; silent 78 ms, failed |
| The same, second run | healthy 0.49 ms; delayed 0.34 ms; silent 0.28 ms, failed | healthy 0.30 ms; delayed 135 ms, failed; silent 194 ms, failed |
| The client alone on one processor, first run | healthy 0.21 ms; delayed 0.42 ms, failed; silent 0.67 ms, failed | healthy 0.06 ms, failed (26 lost); delayed 0.04 ms; silent 0.11 ms |
| The same, second run | healthy 0.13 ms; delayed 0.10 ms; silent 0.41 ms, failed | healthy 0.05 ms; delayed 0.05 ms, failed (one call 299 ms behind); silent 0.38 ms |
| As 2 processes | healthy 0.20 ms; delayed 2.4 ms, failed; silent 0.18 ms, failed | healthy 0.55 ms; delayed 0.26 ms; silent 6.8 ms, failed |
| As 4 processes | healthy 0.55 ms, failed; delayed 1.0 ms, failed; silent 0.30 ms, failed | healthy 0.14 ms; delayed 23 ms, failed; silent 3.1 ms |

In the runs in which it fell behind, the reactor used 26 to 36 % of a processor. With a
processor to itself, the same build at the same rate uses 24 to 43 % and writes its calls
0.2 to 1 ms behind their slots on average. So it was not short of a processor's worth of
work, and it does not wait while a slot is overdue (a turn with work left names no time to
wait for, which the tests hold): it was waiting to be run. The explanation that fits is
the kernel's sharing of two processors by thread among the reactor's one and the servers'
sixty-four. No trace of the scheduler was taken to confirm it.

The two pinned runs that failed for the Blood build failed for a few calls that the client
wrote at most 20 ms late (its own count) and that the server's thread read 300 to 465 ms
late. In the pinned runs all the servers' threads share the other processor.

One more run belongs here. With 32 silent servers, 1 ms and a timeout of 60 s, the fake
servers used 1.6 processors for the whole run (a silent one keeps every unanswered call in
a list that it goes through at each new call). The reference finished in 125 s with 5.7 %
of its sends late. The Blood build got 9 % of a processor, took 302 s, wrote calls up to
178 s behind their slots, and lost 405,318 of its 2,080,000 slots without sending them. As
four processes it took 149 s, was at most 24 s behind, and sent every call. Every slot was
accounted for in each case.

With 100 endpoints at 1 ms (100,000 probes a second) both programs failed the slot check in
every run, pinned or not.

### 4.5 What the measurements do and do not show

- They show that the accounting of the two programs agrees on real sockets beside failing
  endpoints, and that a healthy endpoint loses nothing there.
- They show that the reactor costs less processor time and memory for the same probes, on
  this machine.
- They show that the reactor keeps every timetable at the rates the defaults produce (256
  endpoints at the default interval are 2,560 probes a second) and up to four times that.
- They show a weakness of one thread when processors are short, at a rate twelve times
  that, which the reference's many threads mostly do not have.
- They do not show what either program does when the servers are on another machine, which
  is where servers are. They do not show whether the weakness appears at lower rates on a
  machine that is busier than this one was. Several reactors, tried as several processes,
  helped in some runs and not in others, so they do not show that more reactors would
  remove it.

### 4.6 The probe comparison

`scripts/compare-probe.py --runs 3` plays ten scenarios three times for both programs
against one fake server and checks counts, notes and timings: 540 checks. It has a new
check that goes through the calls slot by slot, so that a slot left out cannot hide in a
summary, and a new scenario in which the server hangs up after every fifth answer (both
programs: 50 probes, 40 lost, give or take one, on two connections, with the same two
notes).

It was run twice, the second time on its own, and failed twice in the same way:

```text
540 checks, 2 failed
strict checks, run as notes: reference: 18 of 51 did not hold; Blood: 17 of 51 did not hold
```

```text
540 checks, 2 failed
strict checks, run as notes: reference: 11 of 51 did not hold; Blood: 12 of 51 did not hold
```

All four failures are one check in one scenario, twice for each program: "highest latency
(only quick replies count)", which allows 5 ms for the slowest of the quick replies of a
server that delays every second reply beyond the timeout. The reference had 18.6 ms and
5.2 ms, the Blood build 6.4 ms and 6.1 ms; the same check passed 16 times in each run. In
phase A0 it failed once for the reference. It is a bound on the single slowest of fifty
samples, on a machine with two processors, and it fails for both programs alike. It was
left as it is: to loosen a check at the moment it fails is the wrong order. Question 9
below asks whether it belongs with the strict checks.

## 5. The measuring script's own errors

Two in its first version, both found by looking at its output before any figure was used:

- It took the most resident memory from the figure the kernel gives when a process ends. A
  process starts with the figure of the process that started it, and the script is larger
  than either program, so both programs showed the script's size. It now reads `VmHWM`
  from `/proc` while the program runs.
- It judged from the load average whether the machine was busy. The load average still
  carries the run before. It now takes the processor time of the whole machine during the
  run, less that of the program, the servers and itself, and marks a run in which the rest
  is more than a twentieth of a processor.

And one in its use: the first complete set of runs was made while tests of this phase were
being written and run on the same machine. It was repeated with nothing else started, and
the script now names the three programs that used most of the rest. The two sets lead to
the same conclusions. They differ in single runs, as section 4.4 shows.

## 6. Mutation check

`scripts/mutation-check.py` plants one defect at a time in a copy of the sources and expects
a test to fail. It has 180 defects now; 70 of them are in the three new modules.

The first run over the new modules, on the tests as they stood then:

```text
52 caught by a test, 1 refused by the compiler, 12 survived, 5 hung, 0 not planted
```

The twelve that survived were each a true statement about the tests: nothing failed when
the reactor began every turn with the first endpoint, kept a finished endpoint's socket,
let an event for no endpoint through unchecked, did not wait for slow servers before a
run, and so on. Each has a test now (section 1). One of the twelve was withdrawn as a
defect instead: "replies are decoded before the other sockets are read" changes nothing
that the simulated clock can see, and the script says so where the entry was. The property
it stood for is tested through the time a read takes.

The five that hung were defects that made the reactor spin: a turn that finds nothing due
and waits for no time at all. The watchdog did not see them because it counted a change of
link state as progress. It now counts only the outcomes of probes, bytes through the
network and the clock. And the reactor itself now has a contract: a turn that has work
ahead and no moment to wait for ends the program with that finding, where it would have
spun silently. "The wait ignores the next deadline" then fails 59 tests.

A second run took the defects that the first had not caught and those added since, two of
them for reads that fail: 19 by their names, on the sources after these changes.

```text
19 caught by a test, 0 refused by the compiler, 0 survived, 0 hung, 0 not planted
```

The complete run, of all 180 defects on sources that no longer changed, took 48 minutes:

```text
177 caught by a test, 0 refused by the compiler, 3 survived, 0 hung, 0 not planted
```

The three, and what each said:

- *"prober: probes after a lost connection are lost at once."* The defect was written for
  the loop of milestone 1. Its text now matches the one place that still sleeps from slot
  to slot: the run of a program that cannot get a poller. No test reached that place. New
  test: "without a poller nothing is sent, and every probe is lost when it comes due and not
  before".
- *"headless: a sentence is printed once for all endpoints."* The sentence an endpoint said
  last was remembered under the first endpoint, and only runs with one silent endpoint
  looked at repeated sentences. New test, with two: "what one endpoint has said does not
  decide what is printed about another".
- *"capacity: the budget is passed at its own figure."* Whether a need of exactly 1 GiB may
  start. No setting gives that figure, since a seat takes 48 bytes and the budget is a power
  of two, so no test through the settings can tell. The first run over the new modules had
  counted this defect as caught. That run was made while tests were still being written,
  and whatever failed then was not a test of this. New test, on a need made by hand: "a
  need of the budget exactly may start, and a byte more may not".

The lesson of the third is about the check itself: a run of it on sources that are being
changed proves nothing, in either direction.

With the three tests added:

```text
180 caught by a test, 0 refused by the compiler, 0 survived, 0 hung, 0 not planted
```

That is the complete run on the sources of this commit (51 minutes;
`build/validation/mutation-a1.log`). The three were also run by themselves first, and each
was caught by one failing test, its new one.

## 7. What was not run, and what is not known

- **No measurement on a controlled host.** Section 4.5 says what that leaves open. It is the
  one thing that stands between the decision for one reactor and calling it final.
- **No real NFS server was probed**, as the briefs require until the owner names the lab's
  endpoints.
- **No handshake probes.** The reference makes one a second for each endpoint and the Blood
  build none, so the reference does a little more in every comparison here.
- **The worst case of the ledger was not produced on real sockets.** It needs stalls at
  chosen moments. It is reached in a test on the simulated host.
- **The cost of decoding is in no test**, since the simulated clock stands still while the
  program computes.
- **Rocky Linux 9 only.** Ubuntu 22.04 and 24.04, the other two targets of the beta, were
  not built on or run on.
- **The simulated host runs one thread.** Nothing here says how Blood's tasks behave, since
  the design uses none.

## 8. Questions for the independent review

1. **The refused run.** A run whose calls in flight could need more than 1 GiB in the worst
   case is refused before it starts; the reference would start it. Is a documented refusal
   the right policy, and is 1 GiB the right figure? (The alternative that the briefs rule
   out is to drop probes.)
2. **The batch's clock reading across turns.** To judge a batch by the reading it began with
   is the reference's rule. In the reactor a batch can be spread over many turns when the
   thread is starved, and a call can then be written long after that reading found it less
   than a timeout overdue (178 s in the worst run of section 4.4). Should a batch that has
   grown old be judged again?
3. **`SENDS_PER_TURN = 4` and `SLOTS_PER_TURN = 256`.** The first is part of the ledger's
   bound; neither was tuned. Is there a reason for other values?
4. **The slots spared at a connection attempt.** Slots that come due while a connection is
   being attempted are lost and not late, as in the reference. The tests hold the three
   cases the reference has; is there a fourth?
5. **One thread on a busy machine.** Is the weakness of section 4.4 acceptable for the beta
   if the controlled measurements confirm it only at rates far above the defaults, or
   should several reactors be built regardless?
6. **The contract in the reactor** ends the program when a turn has work ahead and nothing
   to wait for. A run that ends with a finding was preferred to one that spins. Is that
   the right trade for a tool that is left running?
7. **Sentences on standard error are written by the thread that probes.** A reader that
   stops reading would hold up every endpoint. It is proposed for phase A2; should it have
   been in A1?
8. **The new slot-by-slot check of the comparison** (`compare-probe.py`, `shifted_slots`)
   cannot see a slot that is left out and made up within three slots. Is that limit
   acceptable beside the strict checks?
9. **The 5 ms bound on the highest quick latency** in the comparison failed for both
   programs, once each in two runs (section 4.6). Should it move to the strict checks,
   which are run as notes on a machine like this one?
