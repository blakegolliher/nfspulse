# Risk register

What may make this experiment fail or mislead, how likely that looks today, what is done
about it, and what would show that the risk has come true. Reviewed at the end of each
milestone or phase. Last review: end of phase A2.

Likelihood and impact are each low, medium or high. Evidence is in
[feasibility.md](feasibility.md) unless another place is named.

## Open

### R1. The toolchain changes under us

Blood is pre-alpha. Version 0.0.29 came out on the day milestone 1 was finished on 0.0.28.

- Likelihood high, impact medium.
- **Done about it:** the version is pinned in `package.blood`; `scripts/build.sh` refuses
  another; experiments lock their packages by commit and hash. The project owner has
  decided that 0.0.28 stays unless a blocker is demonstrated
  ([decisions/0012](decisions/0012-owner-decisions-for-beta.md)). An upgrade is a change of
  its own, made between phases, and is accepted only when the whole suite, the mutation
  check and both comparisons pass again.
- **Would show as:** a build or a test that fails after an upgrade; a changed help page
  (the tests hold it byte for byte).

### R2. A test passes on the simulated host and the real program is wrong

The simulated clock stands still while code runs, and the simulated socket takes every write
whole. Left alone, a test on it can prove what the loop does with a reply that arrives at a
given nanosecond, and cannot prove that the clock is read at the right place between two
system calls, or what the loop does when a real kernel behaves less kindly.

- Likelihood medium, impact high: this is the measurement itself.
- **Done about it:** `scripts/compare-probe.py` runs the real program against a real socket
  and compares what the server saw and what was reported with the reference, in ten server
  behaviours, since phase A1 with a check of the slots one by one. Since phase A0, test
  layers make the simulated host take time over a write and a read, refuse a write in part
  or whole, and come back late from a wait, so the place of each clock reading and the
  handling of a partial write are tested
  ([decisions/0005](decisions/0005-effects-and-simulation.md)). What a real kernel does
  with a full send buffer was observed once (`experiments/sendfull.blood`). Since phase A1,
  `scripts/measure-reactor.py` runs the real program against up to a hundred real sockets,
  with servers that answer, answer late, answer nothing, close, or are not there, and
  checks every slot of every endpoint.
- **Phase A0 showed the risk is real, twice.** Milestone 1 had no test for a partial write,
  none for the place of the clock readings, and a wrong figure for the size of the ledger;
  all of its tests passed. Phase A0's own first correction of that figure was wrong again,
  with tests that agreed: on the simulated host no time passes between a clock reading and a
  write, and the worst case needs a stall exactly there.
- **Phase A1 showed it a third time.** Two orders of reading and decoding give the same
  samples on the simulated clock, where decoding takes no time, and different ones on a real
  machine. No simulated test can tell them apart; the mutation check says so where it leaves
  that defect out, and the measurements on real sockets are what stands for it.
- **Phase A2 showed it a fourth time.** What a turn's work costs is invisible on a clock that
  stands still, so a test was added that charges for it
  ([decisions/0008](decisions/0008-concurrency-model.md)). Threads, pipes and signals are not
  simulated at all, and there the scripts that run the program itself found what no test in
  the package had: notes that were left out without being counted, and a signal that the
  reference handles and this build did not
  ([decisions/0015](decisions/0015-output-isolation.md),
  [0018](decisions/0018-continuous-runs.md)).
- **A real NFS server was probed with phase B1**, for some seconds at a time: six addresses, no
  probe lost, and the figures in the range of the reference's ([validation-b1.md](validation-b1.md),
  section 3).
- **Still missing:** long runs against it and other servers (phase D3), and a run under CPU
  pressure (phase D2).
- **Would show as:** latencies that differ from the reference's by more than the stated
  tolerance on the same server.

### R3. One thread cannot keep many endpoints on schedule

The program has one reactor for all endpoints since phase A1
([decisions/0008](decisions/0008-concurrency-model.md)). At a 1 ms interval and a hundred
endpoints that is 100,000 sends a second from one thread.

- Likelihood: **seen**, at 32,000 probes a second on the development machine. Impact high
  for the decision, low for the project: the fallback is a small fixed number of reactors,
  and the state machine of an endpoint does not change for it.
- **Measured in phase A1** ([validation-a1.md](validation-a1.md), section 4; provisional).
  At 10,000 probes a second or fewer, which is four times what 256 endpoints at the default
  interval produce, no run missed or delayed a slot. At 32,000 a second the reactor fell
  behind in five of six runs while it shared both processors with the fake servers, where
  the reference fell behind in two; with a processor to itself it kept up. Run as two or
  four processes it did better in some runs and worse in others. At 100,000 a second both
  programs fell behind in every run.
- **Done about it:** the decision is recorded as provisional. The measuring script can pin
  the client and can run it as several processes, so the same questions can be put on a
  better machine. The fallback is sketched in the decision record.
- **Still needed:** the same matrix on a machine with four or more processors that does
  nothing else, with the servers on another machine. The owner has no such machine
  ([decision 17](decisions/0012-owner-decisions-for-beta.md)), so this risk stays open.
- **Would show as:** a failed slot check of `scripts/measure-reactor.py` for the Blood build
  in a setting where the reference passes.

### R4. Waiting with a nanosecond timeout needs Linux 5.11

`std.sys.Poll.wait` uses `epoll_pwait2` and falls back to a millisecond timeout on older
kernels. The reference uses `ppoll`, which has taken nanoseconds since Linux 2.6.16. On an
old kernel (RHEL 8 has 4.18) this implementation would wake up to a millisecond late for
every send, and count late sends that the reference would not.

- Likelihood high on such systems, impact high there. Not observable on the development
  machine (kernel 5.14).
- **Done about it:** nothing yet. Options for milestone 6: a `ppoll` through a foreign call;
  a timer descriptor in the epoll set; or stating a minimum kernel.
- **Would show as:** a `late` column far above the reference's on a kernel before 5.11.

### R5. The release cannot be a static binary

The reference is released as a static musl binary that runs on any x86-64 Linux. The Blood
build links dynamically against the build machine's glibc (2.34 here), so it would not start
on an older system. The compiler has a musl target, but it needs a musl sysroot that this
machine does not have, and the files that ship with Rust's musl target were not accepted as
one.

- Likelihood medium, impact medium for publication (phase D4), none before.
- **Done about it:** recorded with the exact error in feasibility. **Accepted by the project
  owner for the beta**: dynamic linking against glibc is acceptable, a static musl build is
  wanted and does not block it ([decisions/0012](decisions/0012-owner-decisions-for-beta.md)).
  Phase D4 tests the build on each distribution it claims.
- **Would show as:** `scripts/build.sh` output failing to start on an older distribution.

### R8. The terminal UI needs its own drawing loop

`tui`'s widget tree has no free canvas, so the graphs must be drawn into the `terminal`
package's grid by a loop this project owns. More code than with ratatui, and the display has
to be compared with the reference by eye or by captured grids.

- Likelihood high, impact medium (effort, not feasibility): the upstream process monitor is
  built this way, and `experiments/term` shows the grid and the glyph widths work.
- Decided in milestone 5.

### R9. IPv6 cannot be simulated

The simulated network's addresses are IPv4. IPv6 code paths (address text in brackets, scope
identifiers) can only be tested on real sockets.

- Likelihood certain, impact low: the paths are small. Real-socket tests in milestone 2.

### R10. The tests and the code share one author's misunderstanding

Both were written by the same implementer from the same reading of the reference.

- Likelihood medium, impact high.
- **Done about it:** expected values come from the RFCs and from the reference's observed
  output, not from this code; 439 vectors come from the reference's own RPC functions; the
  whole program is compared with the reference; 180 planted defects must each fail a test;
  and the work stops for an independent review after each phase.
- **It has come true once.** Phase A0 found that a probe lost without a connection was never
  counted as a late send, where the reference counts those the client was too far behind to
  send. Milestone 1 had read the reference's rule for the common case and missed the other,
  the tests repeated the misreading, and the comparison with the reference did not reach
  the case (it needs a stalled client and a lost connection together). It was found by
  reading the reference again, function by function, for the review questions.
- **Phase A1: the planted defects found what the author's tests had left out.** Of the 70
  defects planted in the new reactor, 12 passed every test in the first run and 5 made
  tests run into the runner's time limit. Each survivor pointed at a rule with no test: the
  slots that are older than the timeout when an attempt to connect ends, a read that fails,
  a reply timed at its own read when several sockets are read in one turn, what a server
  had sent of a reply when it hung up, a finished endpoint's socket, the endpoint a turn
  begins with, a stale event while a connection is being opened, an event for an endpoint
  that does not exist, and the wait for slow servers before a run. Each has its test now.
  One defect is left out with the reason (R2). The five that ran into the time limit led to
  a sharper watchdog and to a contract in the reactor
  ([decisions/0013](decisions/0013-liveness-watchdog.md), R16).
- **Phase B1: 23 of 168 new defects were not caught at first.** No whole run of the program had an
  export, and a test of the reserved ports passed although no connection came about. Each has its
  test now ([validation-b1.md](validation-b1.md), section 5).
- **Would show as:** a review finding that no test catches. Each such finding gets a test
  before a fix.

### R11. The command line's text depends on rewriting the library's output

To match clap's words, `options.blood` replaces parts of the text that Blood's `cli` library
produces (`as_the_reference_says`). A new library version can change that text.

- Likelihood medium, impact low: `options_tests` holds the help page and the errors byte for
  byte, so a change fails a test instead of reaching a user.

### R12. Performance on the development machine says little

It is a virtual machine with two CPUs, and during milestone 1 and phase A0 one of them was
fully used by an unrelated process. Tail latencies and wake-up lateness are noisy.

- **Done about it:** no performance claim is made. Numbers are reported with the machine's
  state. The timing checks of the comparison come in two sets, one that holds on a busy
  machine and a strict one for an idle machine
  ([decisions/0010](decisions/0010-differential-testing.md)). Phase D2 needs a quiet machine
  with more cores, and takes no timing figure from this one as evidence.
- **Phase A1:** the unrelated process is gone. The machine still has two processors, which
  the client shares with the servers it probes, and every run of
  `scripts/measure-reactor.py` states how much processor time went to other programs and
  marks the run as provisional above a twentieth of a processor. The measuring script's own
  first version was wrong twice (it judged the machine by a load average that carried its
  own last run, and read the memory of its own process for the client's); both are
  corrected and described in [validation-a1.md](validation-a1.md). The matrix was run
  twice, since other work went on at the machine during the first run; the session's own
  terminal program still used about 4 % of a processor during the second.

### R13. A trap ends the program

Checked arithmetic turns an overflow into exit status 101. That is the wanted behaviour for
wrong arithmetic, and it is also a way for a rare input to stop a long-running monitor.

- Likelihood low, impact medium.
- **Done about it:** all times are unsigned 64-bit nanoseconds; every subtraction of times is
  guarded by a comparison or follows from an ordering that a test checks; the random scripts
  of `prober_tests` run the loop through 300 schedules of delays, stalls and hang-ups.
- **It came close to true in phase A2.** The sum of the client's own latenesses would have
  overflowed in three and a half days on a machine that is a minute behind, and ended the
  monitor for a figure about itself. Every counter was gone through for it, and that one
  stops at its highest value now ([decisions/0018](decisions/0018-continuous-runs.md)).
- **Would show as:** exit status 101. `experiments/tcp.blood` shows one (a disposable
  program that traps on a fragmented reply); the product's assembler has tests for it.

### R14. A check is loosened until it passes

A timing check that fails on a busy machine invites a wider tolerance, and a wider tolerance
can stop seeing the defect the check was written for.

- Likelihood medium, impact high. **It has come true once:** milestone 1 replaced two checks
  on single measurements by middle values, which no longer saw a timetable that slips once
  by a whole interval.
- **Done about it:** the comparison's timetable checks have a self-test on made-up defects
  (`compare-probe.py --self-test`, part of `scripts/validate.sh`), so what a check can and
  cannot see is shown and not assumed. The original checks are kept as strict checks and
  their results are counted for each program in every run.
- **Would show as:** a self-test case that is judged wrong after a change to a tolerance.

### R17. A monitor that stops by its own judgement

Since phase A2 the run ends, with status 3, when the probing loop fails: no poller, no moment
to wait for, or 1,024 turns without progress. Each is a defect or a broken system and not an
event of a network. If one of them can after all be brought about from outside, a monitor is
stopped by what it monitors.

- Likelihood low, impact high.
- **Done about it:** the tests of `reactor_a2_tests.blood` try what a server or the kernel can
  do to the loop (2,000 interrupted waits in a row, stale and repeated events, sockets that
  are ready with nothing to read), and the soak run counts idle turns: the most in a row is
  reported and may not exceed 8.
- **Would show as:** exit status 3, with the reason on standard error.

### R18. The behaviour on other kernels is not known

Every run so far was on the development machine's Linux 5.14. `scripts/platform-check.sh` has
the C library, linker and tools of the three systems of the beta, in containers, and the same
kernel. Ubuntu 22.04 and 24.04 ship 5.15 and 6.8.

- Likelihood of a difference low, impact medium. What is used (epoll, `epoll_pwait2` since
  5.11, signalfd, `TCP_USER_TIMEOUT`) is old and stable.
- **Needed:** the same script's steps on a machine or virtual machine with each system. It
  stays outstanding for the beta until then.

### R19. Every XID of a connection has been used, and one comes again

After 2^32 calls on one TCP connection the XIDs of its first calls are used again: after 49.7
days at one probe a millisecond, 13.6 years at the default interval, and half of that with the
GETATTR timetable. A reply that is a whole turn of 2^32 late would be taken for the answer to
the new call. This is not the numerical wraparound from `0xffffffff` to 0, which is harmless
and tested.

- Likelihood very low: it needs a connection that lasts that long and a server that holds one
  reply back for all of it. Impact low for one sample, high for trust in a run of months.
- **Mitigated in phase B1.** From 2^31 calls on, a connection is replaced by a new one in the
  first moment without a call in flight, and after 2^20 calls more in any case
  ([decisions/0022](decisions/0022-planned-reconnection.md)). The tests lower the limit: no run
  has made 2^31 calls.
- **What is left:** the ledger itself still has the limit, and one test in `flights_tests.blood`
  says so by its name. An endpoint no longer gets there.
- **Would show as:** one answered probe with a latency that is too short, at a server that had
  left a call unanswered 2^32 calls before.

### R20. A counted run waits for a reader that never comes

Since phase A2.1 a run that ended by itself waits without a limit for the reader of its
summary. A script whose pipe is never read hangs until it sends a signal.

- Likelihood low, impact low. **Accepted by the project owner** as the price of never cutting
  off results ([decisions/0015](decisions/0015-output-isolation.md)).
- **Done about it:** every socket is closed before the wait, so no server is probed or kept
  busy; the first signal limits the rest to five seconds, and the second ends it.

### R21. Whether the program meets its performance targets is not known

No host that can decide it was available in phase A2 or A2.1. The targets are 100 and 256
endpoints at the default interval, and a client lateness of at most 1 ms at the 99th
percentile.

- The preliminary runs do not show that the targets can be met. On the development machine the p99
  lateness was above 1 ms in every run, also with 100 endpoints at the default interval, and the
  reference, which shares the machine's two processors with the same servers, was late as well. How
  much of it is the machine is exactly what is not known. Impact high.
- **Needed:** `scripts/validate-performance.sh` with exit status 0 on a host with at least four
  processors of its own ([decisions/0019](decisions/0019-performance-verdict.md)). Until then
  the script answers 3, pending, and every figure from the development machine is preliminary.

## Closed in milestone 0 or 1

| Risk | How it was closed |
| --- | --- |
| Blood cannot wait on a socket with a deadline in nanoseconds | `std.sys.Poll.wait` does (`experiments/timing.blood`) |
| Several calls cannot be outstanding on one connection | `experiments/tcp.blood`; then `prober.blood` and `compare-probe.py` |
| Time-dependent logic cannot be tested without sleeping | `std.sim` (`experiments/sim_tests.blood`; then the scenarios of `prober_tests`) |
| Tasks cannot be cancelled | `experiments/tasks_tests.blood` |
| A signal cannot reach application code, so no summary on Ctrl-C | `std.sys.Signals` gives a descriptor for the poller (`experiments/signals.blood`) |
| A client socket cannot be bound before it connects (`--reserved-port`) | `std.sys.Net.socket`, `bind`, `connect_fd` (`experiments/bind.blood`) |
| The JSON schema cannot be reproduced | `@derive(std.Json)` writes the reference's line byte for byte (`experiments/json_tests.blood`) |
| The command line cannot be reproduced | 33 of 36 compared command lines are byte-identical; the other three are listed |
| No native terminal library | `terminal` resolves offline at the pinned version (`experiments/term`) |

## Closed in phase A0

| Risk | How it was closed |
| --- | --- |
| A loop that waits without time passing never ends on the simulated clock, and the suite hangs | A watchdog in the tests' world stops the test within seconds; a run that hangs fails the mutation check ([decisions/0013](decisions/0013-liveness-watchdog.md)) |
| The ledger's ring could grow beyond its documented size | It did: the documented size was too small, twice. The bound for a client held up anywhere is derived, documented and tested three ways ([decisions/0007](decisions/0007-flight-ledger.md)). Whether the argument is sound is a question for the review |

## Closed in phase A2

| Risk | How it was closed |
| --- | --- |
| R6. `TCP_USER_TIMEOUT` needs the foreign-call service | Built with the one call, tested on the socket and by a server that vanishes ([decisions/0009](decisions/0009-tcp-user-timeout.md)) |
| R7. The summary's percentiles cannot match to the last digit | The reference's histogram was written in Blood. It gives the same percentiles, by vectors made with the reference's own ([decisions/0018](decisions/0018-continuous-runs.md)) |
| R15. The single reactor's output can hold up every endpoint | Each stream has a writer thread and a bounded queue ([decisions/0015](decisions/0015-output-isolation.md)) |
| R16. A contract failure ends a long run | It is a typed failure now, with a summary, a sentence and a status ([decisions/0016](decisions/0016-engine-failure.md)). What is left of it is R17 |

## Closed in phase A2.1

| Risk | How it was closed |
| --- | --- |
| A performance script reports success without having qualified anything | It did. The scripts answer 0 only for a run that measured and met every mandatory target on a suitable host, 1 for a failure or a missing measurement, and 3 when the host cannot decide. Their self-tests plant the mistakes that the review found ([decisions/0019](decisions/0019-performance-verdict.md)) |
| A server that closes its connection ends the whole program by SIGPIPE | It cannot. `std.sys.Net.write` sends with `MSG_NOSIGNAL`. The case `server-resets` of `scripts/output-and-signals.py` has a server that resets its connections while requests are written: some 160 to 220 writes fail with a broken pipe in a run, SIGPIPE is at its default action in that process, and the run goes on to its end with the other endpoint untouched |
| A table that grows needs more memory than the budget counted | The peak counts both tables, and the limit went from 184 endpoints to 183 at the extreme settings ([decisions/0014](decisions/0014-resource-policy.md)) |
| One endpoint's overdue handshakes hold up the others | One attempt for an endpoint in a turn ([decisions/0017](decisions/0017-handshake-probe.md)) |
