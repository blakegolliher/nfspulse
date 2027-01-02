# Validation record: phase A2

Phase A2 completes the probe engine: it closes the findings of the A1 review, adds the TCP
handshake and `TCP_USER_TIMEOUT`, separates the engine from its output, runs without an end,
and stops on a signal. This document is the record of what was checked, with the exact
commands and what they printed, and of what was **not** checked.

> **State: corrected after the review of phase A2, and validated as far as this machine can.** What
> the review found is answered in section 1b. The performance qualification and the kernels of Ubuntu
> are **pending**: they need machines that were not available.

- Date: 2027-01-01.
- Starts from commit `08ccf9b160456da8a26b55185677eb41c8d07384` (phase A1, conditionally
  accepted by the independent review for progression).
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1),
  unchanged. `git diff --stat 49cb3c1 -- . ':!experimental/blood'` from the repository root
  prints nothing.
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0. Clang 20.1.8.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs.
- **The machine is not a measuring machine**: it has half the processors a controlled host
  needs, and the fake servers run on the same two as the program. Every timing figure here is
  provisional, for both programs alike, and qualifies nothing.

Two scripts changed after the runs below had begun, and the program and its tests did not:
`measure-reactor.py`, whose corrected check is the one that the performance run in section 6 used, and
`platform-check.sh`, which now names the tests that fail.

Commands are run from `experimental/blood/` unless a line says otherwise. The whole output of
each step is kept in `build/validation/` (not in git).

## What is outstanding

First, because a list of passed steps hides it:

| | What | Why | What would settle it |
| --- | --- | --- | --- |
| 1 | **The performance qualification**: 100 and 256 endpoints at the defaults, 10,000 probes a second, p99 send lateness of 1 ms, the 5 ms quick-reply check | No controlled host was available | `scripts/validate-performance.sh` on a host with four processors or more, the servers isolated or on another machine |
| 2 | **The decision for one reactor** stays provisional | It rests on 1 | The same |
| 3 | **The kernels of Ubuntu 22.04 and 24.04** | The containers of section 7 share this host's kernel | A virtual machine of each |
| 4 | **Runs longer than an hour** | One hour is what the phase asked for | `scripts/soak.py --minutes N` |
| 5 | **A real NFS server** | Phase B1, with the owner's endpoints | B1 |

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | Passed |
| Blood tests, debug, more seeds, optimized | `scripts/test.sh` | 398 of 398 passed, debug and optimized; the 11 property tests passed on 200 more seeds |
| Reference build | `scripts/build-reference.sh` | Passed: `nfspulse 0.1.1` |
| Rust reference tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 461 passed, 0 failed |
| Protocol and statistics vectors current | `scripts/check-reference-vectors.sh` | Both files are what the reference writes today |
| The ledger's size limit, by exhaustive search | `scripts/ring-bound-search.py`, and with `--weaker-check` | The bound held in every case searched; every one of the checks that are too weak on purpose was noticed |
| Command-line comparison | `scripts/compare-cli.py` | 42 command lines: 39 the same, 3 known differences in wording, 0 failures |
| Self-test of the timing checks | `scripts/compare-probe.py --self-test` | Every planted result was judged as it should be |
| Self-tests of the verdict | `scripts/qualification.py --self-test`, `scripts/measure-reactor.py --self-test`, `scripts/validate-performance.sh --self-test` | Every made-up run came to what it should |
| The language experiments | `blood test` in `experiments/` and `experiments/term/` | 11 and 1 passed |
| Probe comparison, exact checks | `scripts/compare-probe.py --accounting --runs 3` | 222 exact checks, 0 failed. The timing checks ran as notes and decide nothing here: of 156 that hold for a program on an idle machine, 0 did not hold for the reference and 1 for Blood; of 54 strict ones, 16 and 17 |
| Output and signals, on real pipes and processes | `scripts/output-and-signals.py` | 23 cases, all passed |
| `TCP_USER_TIMEOUT` at work | `scripts/user-timeout-behaviour.py` (needs root; a firewall rule on loopback) | All 8 checks passed. With a timeout of 1 s the program gave up the server that vanished after 1.27 s, lost exactly the probes of the outage, was connected again 1.96 s after the server was back, and the other server's endpoint lost none of its 192 probes |
| One hour without an end | `scripts/soak.py --minutes 60` | Every check passed: 140 endpoints, 60.0 minutes, memory and open files bounded, every slot of the healthy servers probed and none lost. Section 5 |
| Mutation check | `scripts/mutation-check.py` | 477 defects planted: 476 caught by a test, 1 refused by the compiler, 0 survived, 0 hung |
| Performance suite | `scripts/validate-performance.sh --anyway` | **PENDING** (exit status 3), for want of a controlled host. No exact check failed; 26 of 654 strict timing checks did, with both programs. Section 6 |
| Platforms | `scripts/platform-check.sh` | Passed in containers of Rocky Linux 9, Ubuntu 22.04 and Ubuntu 24.04: built there, 398 of 398 tests in both builds, and the 23 cases with the program built there and the one built here. The first run on Ubuntu 24.04 failed four tests; section 7. **The kernels of Ubuntu are pending** |

## 1. The findings of the A1 review

| Finding | What was done | Shown by |
| --- | --- | --- |
| **A batch's saved reading could send a request that had expired** | The saved reading still decides which slots belong to a batch. The clock is read again just before each write, and a slot further behind than the timeout is not written: lost and late, once, and no XID is used | `reactor_tests`: "after a stall of half a second...", "one turn takes at most 256 slots...". `reactor_a2_tests`: "a client that is held up by the roll of dice...". `prober_tests` for the nanosecond before, at and after the timeout |
| **No burst after a long pause** | Slots older than the timeout are reported and not sent; those still in time leave four to a turn | "a hundred thousand overdue slots are each reported once, a few hundred to a turn" |
| **Slots missed during a connection attempt** | As in the reference: lost, and no late sends, however late the client gets to them | "slots that came due while there was no connection are not sent on the one that comes up after them..." |
| **Giving up calls was unbounded in a turn** | At most 256 to a turn. A lost connection marks its calls, and they are reported over the turns that follow | "two thousand calls that are overdue at once...", "the 1,500 calls in flight on a connection that is reset..." |
| **Growing the ledger copied every call** | The ledger is made of chunks of 64 seats. Growing adds a chunk and copies none | `flights_tests` |
| **A poller that failed left a blind monitor** | The run ends with a typed failure, a summary of what was measured, a sentence that names the monitor and no server, and exit status 3 | "when the poller fails the loop fails, as a failure of the monitor...", and the tests of interrupted waits, of no moment to wait for, and of turns without progress |
| **Peak memory and open files** | Counted in the model, and a run that cannot have them is refused before it starts | `capacity_tests`, `headless_tests`; [capacity.md](capacity.md) |

## 1b. The findings of the A2 review (phase A2.1)

| Finding | What was done | Shown by |
| --- | --- | --- |
| **1. A missed target or a pending qualification could end with success** | `scripts/qualification.py` gives the result one of three exit statuses, 0, 1 and 3, and every script around it passes that on. The p99 lateness is a failure when it is missing. Endpoints without a latency keep their losses in the sum. The host is judged by affinity, quota and load before the run and by what happened during it ([decisions/0019](decisions/0019-performance-verdict.md)) | The self-tests of the three scripts, part of `validate.sh`. Fourteen planted faults, the review's own among them, were all caught |
| **2. The output policy** | The owner's lifecycle: no limit after a natural end, one absolute moment for both streams after a signal or a failure, the second signal ends the program, a broken pipe or an incomplete summary is status 1, a watcher that fails is said and is status 3 ([decisions/0015](decisions/0015-output-isolation.md)) | Seven tests on the simulated clock, and 23 cases on real processes, seven of which fail on the program of phase A2 |
| **3. Peak memory left out the second table** | Retained memory and transient peak are two figures, the budget is held against the peak, and the ledger notes its own peak. Shrinking and ending were gone through: neither comes near the peak | `flights_tests`, `capacity_tests`; [capacity.md](capacity.md) |
| **4. One endpoint could make 64 attempts to connect in a turn** | One attempt in a turn, beside 64 slots accounted for. Everything that is learnt after the time allowed is a loss; the differences from the reference are in [decisions/0017](decisions/0017-handshake-probe.md) | `handshake_tests`, among them backlogs that succeed and that are refused at once, and each boundary to the nanosecond |
| **5. XIDs that are used again** | Recorded as an open risk for the beta (R19), told apart from the wraparound, with a mitigation and a test that needs no such number of calls ([decisions/0007](decisions/0007-flight-ledger.md)). A write to a connection that the server has closed fails and raises no SIGPIPE | `flights_tests`, "All 2^32 identifiers used up"; the case `server-resets`, and a trace that shows `sendto` with `MSG_NOSIGNAL` |

## 2. What the tests can and cannot see

- The tests run on a simulated host. Its clock stands still while the program works, so it
  cannot show by itself that one endpoint's work holds up another. One test charges a price
  for every event and compares a neighbour's latencies ("when the work of a turn costs
  time..."). It shows the order of the work and not what the work costs on a real processor.
- The servers of these tests answer what reaches them. Each request's slot is known from the
  event the program reports with its XID, and from the server's own log, and not from when it
  arrived.
- Randomized tests print their seed when they fail and repeat with it. `scripts/test.sh` runs
  the property tests on 200 more seeds.
- Blocked pipes, signals and exit statuses are tested on real processes
  (`output-and-signals.py`), since a test layer with state cannot reach a thread.
- That the kernel **accepts** `TCP_USER_TIMEOUT` is a test on a real socket
  (`sockopt_tests`). That it **does** what the program wants of it is a separate script, which
  drops a server's packets with a firewall rule on the loopback interface.

### Branches no test reaches

Each handles a system call that fails, and nothing in the simulation or in
`output-and-signals.py` makes that call fail. They were read and not run:

- `headless.carry_out`: the poller refuses the descriptor of the signals. The simulated signals
  have no descriptor, and a test layer cannot make one. (The reactor's side of it is tested.)
- `headless.run_and`: the signals cannot be watched at all, or a writer thread cannot be
  started. (That `Outbox.open` reports a system that starts no thread is tested.)
- `headless.open_files_limit`: `/proc/self/limits` cannot be read. Nothing is refused then.

## 3. Defects found on the way

In the program, each with a test that failed before the change:

- A poller that returned at once every time would have spun the loop for ever, since a wait with
  time in it counted as progress.
- The last count of notes that were left out was itself left out when the queue was full at the
  end of a run.
- SIGHUP ended the program without a summary, where the reference handles it.
- The sum of the client's latenesses could overflow within days on a machine far behind, and
  would have ended the program.

In the tests and scripts:

- **A test had the defect written down as intended.** With its queue full at the end of a run,
  a stream never told of its last gap. The outbox test of that case expected exactly that. It
  was rewritten, and then the program was changed.
- The sentence about an undelivered summary said that standard output "was not read", also when
  most of it had been. It now says that the summary was not delivered in full.
- `output-and-signals.py` assumed that a fake server logs two calls for each connection. It
  logs more when requests share a connection. The expected number of notes now comes from the
  servers' logs.
- The refusal for too few open files said "1 endpoints need" and "at most 0 endpoints", and its
  test had copied that.
- The platform script installed no Clang, so the build on Ubuntu 22.04 failed for a reason that
  had nothing to do with the program. It now installs version 18 from the LLVM project's own
  packages there, since the system's newest is 15 and Blood needs 16.

- **The performance suite blamed the program for the kernel's doing.** Its first run on the final
  sources ended with 1, failed. At 32,000 probes a second one healthy server had seen one connection
  more than the timetable of handshakes explains, and the check for that counted as exact. In five
  repetitions with each program, the kernel's own count of connections given up for want of an
  acknowledgement (`TCPAbortOnTimeout`) was the number of connections lost, every time: 1, 0, 2, 0, 0
  with the Blood program and 3, 1, 0, 0, 0 with the reference. So `TCP_USER_TIMEOUT` does there what it
  is for, on a machine too busy to acknowledge in time. A connection that the program itself says the
  system gave up is now a matter of time, like a late probe. One that is lost for any other reason is
  still an exact failure. Three made-up runs that were judged wrong before the change are part of the
  self-test.

### Seen once and not explained

With nobody reading its results, a run is to end about five seconds after its last probe. One
such run, out of 31 made by hand while other work used the machine, took 19.2 s. It did end as
it should, with status 1 and the sentence about standard output. The limit is compared with the
clock and is not a count of waits, so a busy machine does not stretch it.

What is known: 17 repetitions took 5.06 to 5.19 s, 7 of them with the disk kept busy by forced
writes. In 13 more, with the program's file dropped from memory before each start, 12 took 5.17
to 5.46 s and one took 6.96 s; its trace shows 1.72 s between `execve` and the program's first
system call, so the time went into loading the program. During the slow run a container was
installing a compiler on the same disk. A slow start is therefore the likely reason. It is not
shown to be the reason, because that run was not traced.

## 4. Mutation check

`scripts/mutation-check.py --jobs 2` plants one defect at a time in the program and asks whether
a test fails. It ran on the sources of this commit, all 477 defects in one run of 59 minutes:

> 476 caught by a test, 1 refused by the compiler, 0 survived, 0 hung, 0 not planted

The one that the compiler refuses is in `headless.blood`. A defect whose tests run into their
time limit counts as not caught; there was none.

Earlier runs of the same list found no fault in the program. They found gaps in the tests,
mostly branches for a system call that fails, and each has a test now. That is where many of the
tests since phase A1 come from: 259 then, 372 when phase A2 went to the review, 398 now.

The check says that the tests notice these defects. It says nothing about a defect that is not
in its list.

## 5. The soak

`scripts/soak.py --minutes 60 --json build/validation/soak-a2.json`: exit status 0, every check
passed. 140 endpoints on loopback (100 healthy, 10 delayed by 2 ms, 10 silent, 10 that close every
connection after five answers, 10 where nothing listens), a probe every 100 ms, a timeout of 2 s,
no `--count`, stopped with SIGINT after 60.0 minutes with 360 readings taken.

| | Found | Limit |
| --- | --- | --- |
| Exit status after SIGINT, within a second | 0 | 0 |
| Healthy and delayed endpoints: slots without a probe, or lost | 0 | 0 |
| Resident memory | 19,328 kB at the first reading, 26,752 kB in the second tenth of the hour, 28,288 kB in the last, 28,672 kB at most | see below |
| Of it the statistics | 24,849 kB | 49,689 kB, their ceiling for these settings |
| Of it everything else | 3,823 kB, and 3,855 kB in a run of one minute | 522 kB more than in the run of one minute |
| Open files | at most 135 in the first half and 135 in the second | 296, counted before the run |
| Threads | 3 in every reading | 3 |
| Waits that came back early; turns in a row without progress | 0; at most 1 | 0; 8 |
| Processor time | 504 s, 14 % of one processor | none |

The reactor made 6,769,335 turns, wrote 4,576,466 requests, and made 51,424 connections, of which
51,294 were lost again, all of them at the ten servers that close theirs. The 120 connections to the
other servers that answer or listen lasted the whole hour. Standard error had
102,658 notes.

**The resident memory did grow, by 1.5 MiB between the second tenth of the hour and the last.** All of
it is statistics: a histogram gets a piece of 8 KiB the first time a latency falls into a range that
had none, and rare slow replies still find such ranges late in a run (the last step, of 384 kB, came
in minute 58). What the program holds beside the statistics did not grow. The statistics have a
ceiling, which follows from the timeout and the number of endpoints, and were at half of it. So the
hour shows that the growth is of the kind that ends. It does not show it ended.

The requests of this run were written 0.09 ms behind their slots in the middle and **18.4 ms at the
99th percentile**. The servers shared the two processors with the program, and small scripts for the
phases after this one ran beside it now and then (one attempt to compile among them, in its first
seconds), so this is no measurement of the program. But it is far from the target of 1 ms.

## 6. Measurements

**Preliminary, and qualified by nothing.** `scripts/validate-performance.sh --anyway` ended with 3,
pending: this machine has two processors where four are asked for, and other programs used 5 % to 49 %
of one during the runs. Of the 22 criteria, 7 are exact and were met, and 15 are limits in time or
counts that this machine cannot decide.

The client had one processor for itself and the fake servers the other (`--pin`). Each run is 20 s.
"Late" is the share of probes sent more than 1 ms behind their slot, as both programs count it.

| Endpoints, interval | Late, Blood and Rust | Lost at healthy servers | Resident memory, MB | Processor time of one processor | Blood: written behind slot, p50 and p99 |
| --- | --- | --- | --- | --- | --- |
| 100, 100 ms | 4.0 % and 3.2 % | 0 and 0 | 15 and 63 | 10 % and 10 % | 0.09 and 3.8 ms |
| 256, 100 ms | 12.1 % and 16.2 % | 0 and 0 | 44 and 143 | 24 % and 19 % | 0.08 and 12.5 ms |
| 256, 100 ms, a quarter failing | 8.3 % and 12.4 % | 0 and 0 | 45 and 143 | 21 % and 19 % | 0.08 and 8.8 ms |
| 100, 10 ms (10,000 a second) | 9.1 % and 13.8 % | 0 and 0 | 17 and 60 | 35 % and 36 % | 0.04 and 10.1 ms |
| 256, 25 ms (10,240 a second) | 13.0 % and 21.6 % | 0 and 0 | 39 and 144 | 41 % and 42 % | 0.04 and 24.9 ms |
| 32, 1 ms (32,000 a second) | 7.2 % and 12.3 % | 27 and 0 | 9 and 24 | 45 % and 59 % | 0.03 and 8.6 ms |
| 256, 8 ms (32,000 a second) | 19.4 % and 72.8 % | 3,184 and 2,933 | 44 and 149 | 60 % and 64 % | 0.06 and 37.2 ms |

What can be said:

- **The target of 1 ms at the 99th percentile was missed in every setting here**, by a factor of four
  with 100 endpoints at the default interval. Half of all probes left within 0.1 ms. Whether the rest
  is the machine or the program is the question that a controlled host has to answer.
- Every slot had exactly one outcome in every run, and no server saw a call or a connection too many.
- At 32,000 probes a second both programs lose probes at healthy servers on this machine.
- Two runs of the suite almost two hours apart gave late shares that differ by a factor of two for
  the same program (2.0 % and 4.0 % for Blood, 1.2 % and 3.2 % for Rust in the first setting). The table
  does not show that one program is faster than the other. The memory figures did not vary like that.

In the strict comparison with the reference (`compare-probe.py --strict`) 26 of 654 checks failed, all
of them limits in milliseconds: 12 with Blood and 14 with the reference.

## 7. Platforms

`scripts/platform-check.sh` installs a compiler in a fresh container of each system, builds the
program there, runs the tests of the package in both builds, and then runs
`scripts/output-and-signals.py` twice: with the program built there, and with the one built on this
machine. All three share this machine's kernel, 5.14.0.

| System | C library | Clang | Tests, debug and optimized | Output and signals, built there and built here |
| --- | --- | --- | --- | --- |
| Rocky Linux 9.9 | 2.34 | 22.1.8 | 398 and 398 of 398 | 23 and 23 of 23 |
| Ubuntu 22.04.5 | 2.35 | 18.1.8, from the LLVM project | 398 and 398 of 398 | 23 and 23 of 23 |
| Ubuntu 24.04.5 | 2.39 | 18.1.3 | 398 and 398 of 398, in the second run | 23 and 23 of 23, in both runs |

The program asks for nothing but the C library, in version 2.34 or newer, wherever it is built. So the
one built on Rocky 9 runs on all three.

**The first run on Ubuntu 24.04 failed**: 4 of the 398 tests in the debug build, while the same tests
passed in the optimized build minutes later. The script kept only the last lines, so which four is not
known. Seventeen forgotten programs of other work were using this machine at the time. In the second
run, with them gone, all 398 passed.

To see what load does to the tests, they were run here beside seventeen programs that only compute. Two
of the 398 failed, both for one reason: the test runner stops a case after 30 s, and these two
simulate hundreds of endpoints. No assertion failed. That is the likely reason for the four as well,
and it is not shown to be, because their names are lost. The script now prints the names of tests that
fail or run out of time.


## 8. Questions for the review

1. The engine's failure has an exit status of its own, 3, which the reference does not have. Is
   that wanted ([decisions/0016](decisions/0016-engine-failure.md))?
2. When should the planned new connection of R19 be built
   ([decisions/0007](decisions/0007-flight-ledger.md)), and is half of the 2^32 the right limit?
   The proposal is phase B1.
3. The latency of a handshake ends when the wait returned, and not when the kernel finished the
   connection ([decisions/0017](decisions/0017-handshake-probe.md)). On a busy client it
   includes the client's own delay, as the reference's does.
