# Validation record: phases B2 and B3

Phase B2 keeps what was measured second by second, in bounded memory. Phase B3 writes it: with
`--json` the program prints one JSON object for each second, with every endpoint in it. This
document is the record of what was checked, with the exact commands and what they printed, and of
what was **not** checked.

- Date: 2027-01-01.
- Starts from commit `74d63c3ca82e2aa7f6b65057fbf23b498eb922d7` (phase B1). By the owner's decision of 2027-01-01 this phase did
  not wait for a review ([decision 15](decisions/0012-owner-decisions-for-beta.md)).
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1),
  unchanged. `git diff --stat 49cb3c1 -- . ':!experimental/blood'` from the repository root
  prints nothing.
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0. Clang 20.1.8.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs. It is
  not a measuring machine, and no timing figure here qualifies anything.

Commands are run from `experimental/blood/` unless a line says otherwise. The whole output of
each step is kept in `build/validation/` (not in git).

## What is outstanding

| | What | What would settle it |
| --- | --- | --- |
| 1 | **The whole mutation check and an hour's soak on these sources.** They are made once for B1, B2, B3 and C, at the end of C. This phase ran the planted defects that are new or had to be moved, and a soak of ten minutes | The record of phase C |
| 2 | **A reader that stops for so long that 256 MiB of lines wait.** The end of such a run is tested with a smaller queue and a simulated writer, and not with a real pipe | A run of many hours, or a smaller limit in a build for the test |
| 3 | What was pending before: long runs against real NFS servers, the performance qualification, the kernels of Ubuntu | [validation-b1.md](validation-b1.md), [validation-a2.md](validation-a2.md) |

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | Passed |
| Blood tests, debug, more seeds, optimized | `scripts/test.sh` | 570 of 570 passed, debug and optimized (510 before this phase); the property tests passed on 200 more seeds |
| Rust reference tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 461 passed, 0 failed |
| Protocol, export and statistics vectors current | `scripts/check-reference-vectors.sh` | All three files are what the reference writes today |
| The ledger's size limit, by exhaustive search | `scripts/ring-bound-search.py`, and with `--weaker-check` | The bound held in every case searched; every check that is too weak on purpose was noticed |
| Command-line comparison | `scripts/compare-cli.py` | 50 command lines: 47 the same, 3 known differences in wording, 0 failures |
| Probe comparison, exact checks | `scripts/compare-probe.py --accounting --runs 3` | 522 exact checks, 0 failed. The timing checks ran as notes, at the lowest priority: of 195 that hold for a program on an idle machine, 3 did not hold for the reference and 1 for Blood; of 66 strict ones, 16 did not hold for the reference and 18 for Blood |
| The JSON lines of both programs | `scripts/compare-json.py` | 382 checks, 0 failed |
| Output and signals, on real pipes and processes | `scripts/output-and-signals.py` | 24 cases, all passed |
| The port mapper and reserved source ports, over real sockets | `scripts/privileged-ports.py` | 23 checks, 0 failed |
| Self-tests of the comparisons and verdicts | the same scripts with `--self-test` | Every planted result was judged as it should be |
| The language experiments | `blood test` in `experiments/` and `experiments/term/` | 11 and 1 passed |
| Mutation check, this phase's defects | `scripts/mutation-check.py` with `--named` for each | 82 planted defects, new or moved: 81 caught by a failing test, 1 refused by the compiler. It took new tests to get there; section 3 |
| Ten minutes of JSON lines, with an export | `scripts/soak.py --lines --export --minutes 10` | The first run failed two checks. After the correction every check passed; exit status 0; section 4 |

`scripts/validate.sh` ran all but the last two rows in one go, on the sources as they are committed.

## 1. What was built, and what shows it

| Part | Shown by |
| --- | --- |
| The seconds of a run: ordered latencies, counts, percentiles, layers, and a window over them | `history_tests`, one of them a property test against a sorted list |
| Which layer of an endpoint is slow beside its peers, by the reference's rule | `slowness_tests` |
| A line once every probe of its second has an outcome, in order | `second_log_tests`, `headless_tests` |
| No pause in the probing: at most 16 endpoints are added to a line in a turn | `second_log_tests`: "a step adds a bounded number of endpoints and says that there is more" |
| Lines are never left out; a run that nobody reads ends with a sentence | `outbox_tests`, `headless_tests`; [0023](decisions/0023-json-lines.md) |
| The lines of the reference | `compare-json.py`: both programs at the same time, in seven runs, and the ways such a run ends |

## 2. What the comparison of the lines covers, and what it does not

It compares the keys, their order, the punctuation, the places of `null`, the seconds, and what became
of every probe, exactly. Latencies are of each run and cannot be equal: for them it checks the order
of the least, the median and the greatest, and that the layers follow from the medians of the same
line by the reference's rule.

Two mistakes of the comparison itself were found when it was first run, and none of the program. It
took the network layer for the handshake's median, where the rule holds it below the medians of the
deeper probes: the reference failed that check as well. And one of its runs asked for an interval
above the 1,000 ms that both programs allow.

## 3. What the planted defects found

81 defects were planted at first: those of this phase, and older ones whose place in the code had moved. The
first run caught 74, and the compiler refused one. **Four survived and two were stopped by the time
limit**, which does not count as caught. All six are about handing the lines out, and the program was
right in each place. Nothing in the program was changed for it.

| What was missing | What was added to `headless_tests` |
| --- | --- |
| A whole run with JSON lines and an export. With GETATTR's timetable taken for NULL's, its probes were counted in the wrong second | A run with a probe every 400 ms, in which the two kinds fall into different seconds |
| A run in which more endpoints are ready for a line at once than one step takes in (16). The last line could be missing, or wait for the next probe | Two runs with twenty endpoints, of which the first is the slowest: the line is there at the end, and it is written at the moment its second is complete, to the nanosecond of the simulated clock. With the last one the slowest, as these tests had it at first, they passed with the defects in place |
| A disk that is full | A run that ends with status 1 and the sentence; `compare-json.py` had it on a real file system only |
| Two tests that went on for ever with the defect in place | One of them now has a count of probes. For the other the watchdog of the tests counts what is written, and stops a program that writes without end |

Each of the six was tried again with the new tests and caught. The other 75 were not tried again: the
tests that caught them are still there, and the program has changed since in one line only (section 4).
That line is a planted defect of its own now, and it and the two beside it were tried and caught.

## 4. The soak

The first run of ten minutes **failed two checks**, and neither was set aside.

**19 waits had come back early with nothing to report.** That was a mistake of the program. When a line
has still to be gone on with, the reactor is told not to sleep before the next turn, and it counted
such a wait as one that came back early for no reason. Only the count was wrong, and it is one that the
benchmark's build prints; no probe was touched by it. `reactor_a2_tests` has a test for it, which failed
before the correction, and it is one of the planted defects now.

**Beside its statistics the program had 1,276 kB more than in a run of one minute, where 524 kB are
allowed.** This is **explained only in part**. Two further runs of ten minutes, made side by side to find the
cause, had 164 kB more and 236 kB less, one of them with huge pages switched off for the program. So it
is no memory that is lost steadily with the lines. In the run that failed, the resident memory had gone
up by about 2 MiB at a time, three times within a minute, as it does when the kernel puts a huge page in
the place of small ones, which it may do in the heap as well. Neither of the two runs showed that again,
and the soak did not record huge pages in the heap. The limit was left as it was, and the soak reports
them from now on. One of those two runs also had windows
of ten seconds with fewer calls than they should have; two soaks at once are more than this machine is
meant to carry, and they were made for the memory only.

**The run on the sources as they are committed**, with nothing beside it, passed every check; the exit
status was 0. It had the 140 endpoints of phase B1's soak, a probe of each kind every 100 ms, an export,
and JSON lines.

| | |
| --- | --- |
| Lines | One for each second from 0 to 596 |
| Requests written; connections made; lost; attempts that failed | 1,375,247; 12,070; 11,960; 2,140 |
| Waits that came back early | 0 |
| Resident memory | 34,560 kB in the second tenth of the run, 36,416 kB in the last, 36,480 kB at most |
| Of that, statistics, which grow up to a ceiling | 30,250 kB of 74,426 kB |
| Everything else, against a run of 60 seconds | 6,230 kB against 6,142 kB: 88 kB more, and 512 kB are allowed |
| Huge pages in the heap at the end | 10,240 kB |
| Open files; threads | At most 135 in both halves, and 436 were counted on beforehand; 3 throughout |
| Processor | 26.2 % of one in the middle, 28.0 % in the busiest window |
| Written behind the slot | p50 0.087 ms, p99 11.330 ms, p99.9 34.406 ms, most 84.971 ms |

This run had huge pages in its heap, and about 6.2 MB beside its statistics. The two runs that had none
there had 4.8 MB, and the run that failed went from 4.8 MB in its first minute's measure to 6.0 MB. That
fits the conjecture that the kernel put huge pages into the heap in the middle of the run that failed.
It does not prove it, since that run did not record them. It also means that the check is weaker when
the short run has such pages as well, as it seems to have had here. The run of an hour at the end of
phase C is the better test.

## 5. Questions for the review

1. A run that nobody reads ends with status 1 once 256 MiB or 65,536 lines wait. Is that the right
   end, or should such a run go on and leave lines out?
2. Is the limit of 16 endpoints to a turn small enough? It was chosen by reasoning about the time a
   turn takes, and not by a measurement on a controlled host.
