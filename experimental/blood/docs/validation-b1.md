# Validation record: phase B1

Phase B1 adds the metadata path: with `--export` the program asks the server's MOUNT service for
the export's file handle and then probes it with GETATTR, on a timetable of its own beside the
NULL probes. This document is the record of what was checked, with the exact commands and what
they printed, and of what was **not** checked.

- Date: 2027-01-01.
- Starts from commit `8651a4d750245eb32a9083585614ff57c67a1cf0` (phase A2.1). By the owner's
  decision of 2027-01-01 this phase did not wait for the review of A2.1
  ([decision 15](decisions/0012-owner-decisions-for-beta.md)).
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1),
  unchanged. `git diff --stat 49cb3c1 -- . ':!experimental/blood'` from the repository root
  prints nothing.
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0. Clang 20.1.8.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs. It is
  not a measuring machine, and no timing figure here qualifies anything.

Commands are run from `experimental/blood/` unless a line says otherwise. The whole output of
each step is kept in `build/validation/` (not in git).

## What is outstanding

| | What | Why | What would settle it |
| --- | --- | --- | --- |
| 1 | **Other real NFS servers, and long runs.** One server in a lab was probed, for some seconds at a time; section 3 | The owner named one server and one export | Phase D3 |
| 2 | **The whole mutation check and an hour's soak on these sources** | They are made once for B1, B2, B3 and C, at the end of C. This phase ran the planted defects that are new or had to be moved, and a soak of ten minutes | The record of phase C |
| 3 | What was pending at the end of A2.1: the performance qualification, the kernels of Ubuntu | There is no machine with more than two processors ([decision 17](decisions/0012-owner-decisions-for-beta.md)), and none with those kernels | [validation-a2.md](validation-a2.md) |

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | Passed |
| Blood tests, debug, more seeds, optimized | `scripts/test.sh` | 510 of 510 passed, debug and optimized (398 before this phase); the property tests passed on 200 more seeds |
| Rust reference tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 461 passed, 0 failed |
| Protocol, export and statistics vectors current | `scripts/check-reference-vectors.sh` | All three files are what the reference writes today |
| The ledger's size limit, by exhaustive search, two timetables included | `scripts/ring-bound-search.py`, and with `--weaker-check` | The bound held in every case searched; every check that is too weak on purpose was noticed |
| Command-line comparison | `scripts/compare-cli.py` | 50 command lines: 47 the same, 3 known differences in wording, 0 failures |
| Probe comparison, exact checks | `scripts/compare-probe.py --accounting --runs 3` | 522 exact checks, 0 failed. The timing checks ran as notes, at the lowest priority: of 195 that hold for a program on an idle machine, 2 did not hold for either program; of 66 strict ones, 17 did not hold for the reference and 22 for Blood |
| Output and signals, on real pipes and processes | `scripts/output-and-signals.py` | 24 cases, all passed |
| The port mapper and reserved source ports, over real sockets | `scripts/privileged-ports.py` | 23 checks, 0 failed. Both programs asked GETPORT, MNT and UMNT in that order, sent the same calls with the same user and group, and with `--reserved-port` left from ports 1022 and 1023. Without the right to do so both said the same sentence and sent nothing |
| Self-tests of the comparisons and verdicts | the same scripts with `--self-test` | Every planted result was judged as it should be |
| The language experiments | `blood test` in `experiments/` and `experiments/term/` | 11 and 1 passed |
| Mutation check, this phase's defects | `scripts/mutation-check.py` with `--named` for each | 168 planted defects, new or moved: 167 caught by a failing test, 1 refused by the compiler. It took new tests to get there; section 5 |
| Ten minutes without an end, with an export | `scripts/soak.py --export --minutes 10` | Every check passed; exit status 0; section 4 |

## 1. What was built, and what shows it

| Part | Shown by |
| --- | --- |
| The messages: GETPORT, MNT, UMNT, GETATTR, AUTH_SYS | `export_vectors_tests`: 21 tests against bytes written by the reference's own code. `portmap_tests`, `mount_tests`, `nfs3_tests`, `identity_tests` for replies that are cut short, too long or not of the protocol |
| Fetching the handle | `root_handle_tests`: each step, each way to fail, the limit on each wait and on the whole |
| The second timetable | `export_tests`: half an interval behind the first, on the same connection, in the order of the scheduled times |
| A server whose metadata path fails | `export_tests`: a GETATTR that is refused or hangs costs GETATTR probes only, and the NULL probes are as ever |
| An endpoint without its handle | `export_tests`: it is down, its slots are lost and not late, and its neighbour notices nothing |
| Source ports below 1024 | `connection_tests`; `export_tests`: a run with such ports, and one that loses its connection and has to search for another port; `privileged-ports.py` |
| The program's own run with an export | `headless_tests`: the rows and layers of the summary, an export that is refused, a wrong `--mount-port`, no right to a source port, a server that still lists the client |
| The planned new connection | `export_tests`: no probe lost or late on a fast network, the slots that wait on a slow one, a server that is gone at that moment, a connection that is never without a call |
| The same behaviour as the reference | Eight scenarios with an export in `compare-probe.py`, eight more command lines in `compare-cli.py` |

## 2. Where it differs from the reference on purpose

[compatibility.md](compatibility.md) has the whole list. New in this phase:

- All endpoints fetch their handles at the same time. The reference takes one after another, so
  one silent server delays the start of the others ([0020](decisions/0020-export-handle.md)).
- One search for source ports serves all endpoints ([0021](decisions/0021-source-ports.md)).
- A connection that has carried 2^31 calls is replaced before an XID can repeat
  ([0022](decisions/0022-planned-reconnection.md)). No run has made that many calls: the tests
  lower the limit.

## 3. A real NFS server

The owner named an NFS server in a lab and one export of it. Its name resolves to six addresses, and
it is on the network of this machine. Both programs probed it at the default interval with the same
arguments, one after the other.

| Run | Reference | Blood |
| --- | --- | --- |
| `--export` without `--reserved-port` | The server refuses the export (`MNT3ERR_ACCES`); the advice to use `--reserved-port`; status 1 | The same, word for word |
| `--count 20 --export --reserved-port`, by name | Six endpoints, 120 NULL and 120 GETATTR, none lost, no error | The same counts |
| `--count 50 --export --reserved-port`, by six addresses | 300 and 300, none lost, no error. Medians: NULL 0.27 to 0.35 ms, GETATTR 0.38 to 0.50 ms | 300 and 300, none lost, no error. Medians: NULL 0.32 to 0.38 ms, GETATTR 0.45 to 0.53 ms |

This went through the server's own port mapper at port 111 and its MOUNT service. Nothing was mounted
or written, and no failure was brought about. The planted defects were being tried on the same two
processors at the time, so these latencies compare nothing.

With nothing else running, each program then sent 100 NULL and 100 GETATTR probes to one of the
addresses while `tcpdump` recorded the connection on this machine. No probe was lost, and every reply
was found in the recording. The recording gives the time between a request and its reply at the
network interface, in which neither program's own work has a part. Medians, in ms:

| | NULL, as the program says | NULL, as recorded | GETATTR, as the program says | GETATTR, as recorded |
| --- | --- | --- | --- | --- |
| Reference | 0.474 | 0.243 | 0.572 | 0.378 |
| Blood | 0.408 | 0.237 | 0.581 | 0.400 |

Both programs add about 0.2 ms to what the network and the server take. It is one run of each, so it
does not say that either program is the better one.

**One bad run that is not explained.** A build that already had the code of the next phases in it
probed the six addresses for eight seconds while the mutation check used both processors, moments
after the priority of that check had been lowered in part. Of 960 probes 734 were late and 276 lost.
The same command just before it lost none and had 11 late. About nine runs since lost none, one of
them 40 seconds long with 4,800 probes. A late probe says that the client did not get to send in time,
which fits a machine that was overloaded, but what happened in those eight seconds was not recorded.
It is therefore noted here as unexplained, and a run that shows it again is to be looked into.

## 4. The soak

`scripts/soak.py --export --minutes 10`, on 2027-01-01 with nothing beside it: 140 endpoints (100
healthy, 10 delayed, 10 silent, 10 that close the connection, 10 that cannot be reached), a probe of
each kind every 100 ms, a timeout of two seconds. Every check passed and the exit status was 0.

| | |
| --- | --- |
| Requests written; connections made; lost; attempts that failed | 1,375,151; 12,070; 11,950; 2,140 |
| Resident memory | 32,960 kB in the second tenth of the run, 37,888 kB in the last, 38,016 kB at most |
| Of that, statistics, which grow up to a ceiling | 33,538 kB of 74,426 kB |
| Everything else, against a run of 60 seconds | 4,478 kB against 4,406 kB: 72 kB more, and 525 kB are allowed |
| Open files | At most 145 in the first half and 145 in the second; 436 were counted on beforehand |
| Threads | 3 throughout |
| Processor | 25.5 % of one in the middle, 27.8 % in the busiest window |
| Written behind the slot | p50 0.087 ms, p99 15.049 ms, p99.9 55.181 ms, most 162.996 ms |

Ten minutes cannot show a leak that is slow. The run of an hour is made at the end of phase C.

## 5. What the planted defects found

The first run of the 168 defects caught 144, and the compiler refused one. **21 survived and 2 were
stopped by the time limit**, which does not count as caught. The program was right in each of these
places, but no test would have noticed if it had not been. Nothing in the program was changed for it.

| What was missing | What was added |
| --- | --- |
| The test of reserved ports passed although no connection came about: the simulated network refuses to give a port to a socket that does not listen, so every attempt failed, each from a port of the right kind | The simulated machine keeps its own list of free ports, and the test also asks that the connections were made and the probes answered |
| No run of the whole program had an export. Six defects in `headless.blood` survived, among them GETATTR counted as NULL | Six whole runs in `headless_tests`, with simulated servers that act whenever the program waits |
| The search for a source port over several turns, and that it passes over the last port used | A run on a machine with two free ports, in which a connection is lost |
| Time limits at their exact moment; an attempt from a reserved port that takes its time | Tests in `root_handle_tests` and `connection_tests` |
| An endpoint that is done while it still fetches; a client that is held up with the reply already there | Runs in `export_tests` |
| The words for a path of an export that is empty or too long | A test in `options_tests` |
| A test that went on for ever with the defect in place, as its time did pass | The driver of `export_tests` ends a run that goes on long after its last probe |

One of the two that were stopped by the time limit needed no new test: eight tests had failed
beside the one that was stopped, and it was caught when it was tried again. Why that test took so
long the first time was not found out; the check ran at the lowest priority then. Each of the 23 was tried again with the tests as they are
now, or as they were shortly before, and caught. The other 145 were not tried again: the program is
the same, one test was made stricter, and none was taken away.

## 6. Questions for the review

1. Is fetching all handles at once the right thing towards a server behind many addresses, which
   then sees as many MNT calls within a moment as there are endpoints?
2. An endpoint whose export is refused during a run stays down and is asked again with every
   attempt to connect, as in the reference. Is that wanted for a refusal that waiting cannot help?
3. A handle that goes stale is not fetched again, as in the reference. Every GETATTR is then an
   error reply. Should the program do better than the reference here, once both can change?
