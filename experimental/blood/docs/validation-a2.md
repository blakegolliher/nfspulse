# Validation record: phase A2

Phase A2 completes the probe engine: it closes the findings of the A1 review, adds the TCP
handshake and `TCP_USER_TIMEOUT`, separates the engine from its output, runs without an end,
and stops on a signal. This document is the record of what was checked, with the exact
commands and what they printed, and of what was **not** checked.

> **State: in review, final validation outstanding.** The program, its tests and its documents are
> here to be read. The runs that the phase asks for on the final sources are not done: each such
> line says "not run yet". What can be said today is that all 372 tests of the package pass in a
> debug build, and that the 17 cases of `scripts/output-and-signals.py` passed on this program.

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
| Build | `scripts/build.sh` | Not run yet on these sources <!-- BUILD --> |
| Blood tests, debug, more seeds, optimized | `scripts/test.sh` | Not run yet on these sources <!-- BLOODTESTS --> |
| Reference build | `scripts/build-reference.sh` | Not run yet on these sources <!-- REFBUILD --> |
| Rust reference tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | Not run yet on these sources <!-- RUSTTESTS --> |
| Protocol and statistics vectors current | `scripts/check-reference-vectors.sh` | Not run yet on these sources <!-- VECTORS --> |
| The ledger's size limit, by exhaustive search | `scripts/ring-bound-search.py`, and with `--weaker-check` | Not run yet on these sources <!-- RINGBOUND --> |
| Command-line comparison | `scripts/compare-cli.py` | Not run yet on these sources <!-- CLI --> |
| Self-test of the timing checks | `scripts/compare-probe.py --self-test` | Not run yet on these sources <!-- SELFTEST --> |
| Probe comparison, exact checks | `scripts/compare-probe.py --accounting --runs 3` | Not run yet on these sources <!-- PROBE --> |
| Output and signals, on real pipes and processes | `scripts/output-and-signals.py` | Not run yet on these sources <!-- OUTPUT --> |
| `TCP_USER_TIMEOUT` at work | `scripts/user-timeout-behaviour.py` (needs sudo) | Not run yet on these sources <!-- USERTIMEOUT --> |
| One hour without an end | `scripts/soak.py --minutes 60` | Not run yet on these sources <!-- SOAK --> |
| Mutation check | `scripts/mutation-check.py` | Running, about half judged: see section 4 <!-- MUTATION --> |
| Performance suite | `scripts/validate-performance.sh --anyway` | **PENDING** whatever it prints, for want of a controlled host. Not run yet on these sources <!-- PERFORMANCE --> |
| Platforms | `scripts/platform-check.sh` | Not run yet on these sources <!-- PLATFORMS --> |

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
- `headless.wait_for`: the wait for a signal fails while a reader is being waited for. It is
  taken for no signal.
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

**Not finished.** `scripts/mutation-check.py` plants one defect at a time in the program and asks
whether a test fails. It is running on the sources of this commit's program files while this is
written. About half of its list is judged. It found no fault in the program. It found gaps in the
tests, mostly branches for a system call that fails, and each has a test now: the suite grew from
363 to 372. The defects that got through, and those added since, are to be run again. The counts
go here when that is done.
<!-- MUTATIONTEXT -->

## 5. The soak

**Not run yet** on these sources.
<!-- SOAKTEXT -->

## 6. Measurements

**Not run yet** on these sources. This machine cannot qualify the program in any case; see "What is
outstanding".
<!-- MEASURETEXT -->

## 7. Platforms

**Not run yet** on these sources. An earlier run on Ubuntu 22.04 failed to build for want of a new
enough Clang. The script installs one now, and that step alone was tried in a container.
<!-- PLATFORMTEXT -->

## 8. Questions for the review

1. The engine's failure has an exit status of its own, 3, which the reference does not have. Is
   that wanted ([decisions/0016](decisions/0016-engine-failure.md))?
2. A results stream that nobody reads ends the run as failed after five seconds
   ([decisions/0015](decisions/0015-output-isolation.md)). The reference waits: with a full
   pipe as its standard output it was still there after 20 s, and 5 s after a SIGTERM. The
   limit has a price: from about 180 endpoints on, a summary that is read in a pager is cut off
   while its reader is still looking at the first screen. The alternative is to wait without a
   limit when a run has ended by itself, and to apply the limit after a signal only. Which is
   wanted?
3. The latency of a handshake ends when the wait returned, and not when the kernel finished the
   connection ([decisions/0017](decisions/0017-handshake-probe.md)). On a busy client it
   includes the client's own delay, as the reference's does.
4. `OTHER_DESCRIPTORS`, sixteen open files beside the endpoints', is an allowance and not a
   count. Is refusing a run on it acceptable?
