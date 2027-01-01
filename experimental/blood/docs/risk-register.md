# Risk register

What may make this experiment fail or mislead, how likely that looks today, what is done
about it, and what would show that the risk has come true. Reviewed at the end of each
milestone or phase. Last review: end of phase A0.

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
  behaviours. Since phase A0, test layers make the simulated host take time over a write and
  a read, refuse a write in part or whole, and come back late from a wait, so the place of
  each clock reading and the handling of a partial write are tested
  ([decisions/0005](decisions/0005-effects-and-simulation.md)). What a real kernel does
  with a full send buffer was observed once (`experiments/sendfull.blood`).
- **Phase A0 showed the risk is real, twice.** Milestone 1 had no test for a partial write,
  none for the place of the clock readings, and a wrong figure for the size of the ledger;
  all of its tests passed. Phase A0's own first correction of that figure was wrong again,
  with tests that agreed: on the simulated host no time passes between a clock reading and a
  write, and the worst case needs a stall exactly there.
- **Still missing:** a comparison against a real NFS server over a real network (phase D3,
  with the owner's endpoints), and a run under CPU pressure (phase D2).
- **Would show as:** latencies that differ from the reference's by more than the stated
  tolerance on the same server.

### R3. One thread cannot keep many endpoints on schedule

The proposal for milestone 2 is one reactor for all endpoints. At a 1 ms interval and a
hundred endpoints that is 100,000 sends a second from one thread.

- Likelihood medium, impact high for the proposal, low for the project: the fallback is a
  small fixed number of reactors.
- **Done about it:** nothing yet beyond measuring the single wait (wake-up lateness, see
  feasibility). The decision record for milestone 2 must contain the measurement, against the
  reference, before the design is adopted.
- **Would show as:** late sends in a multi-endpoint run where the reference has none.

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

### R6. `TCP_USER_TIMEOUT` needs the foreign-call service

The standard library sets no socket option that it does not already know.

- Likelihood certain if the option is kept, impact low: one call of `std.os.set_option`
  under the `std.os.Libc` service, shown to work in `experiments/tcp.blood`. It needs
  `ffi: Ffi {}` in the manifest, and no C code of our own.
- **Done about it:** [decisions/0009](decisions/0009-tcp-user-timeout.md). The project owner
  has approved the approach: a narrowly scoped foreign-call permission is acceptable and
  must be documented. Phase A2 implements it.

### R7. The summary's percentiles cannot match to the last digit

The reference reads them from an HDR histogram with three significant digits. There is no
such histogram among Blood's packages.

- Likelihood high, impact medium: either the bucket rule is implemented here, or the output
  changes by up to 0.1 %, which needs the owner's approval.
- **Done about it:** the difference is stated in the summary's own text and in
  [compatibility.md](compatibility.md). Decided in milestone 4.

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
  whole program is compared with the reference; 106 planted defects must each fail a test;
  and the work stops for an independent review after each phase.
- **It has come true once.** Phase A0 found that a probe lost without a connection was never
  counted as a late send, where the reference counts those the client was too far behind to
  send. Milestone 1 had read the reference's rule for the common case and missed the other,
  the tests repeated the misreading, and the comparison with the reference did not reach
  the case (it needs a stalled client and a lost connection together). It was found by
  reading the reference again, function by function, for the review questions.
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

### R13. A trap ends the program

Checked arithmetic turns an overflow into exit status 101. That is the wanted behaviour for
wrong arithmetic, and it is also a way for a rare input to stop a long-running monitor.

- Likelihood low, impact medium.
- **Done about it:** all times are unsigned 64-bit nanoseconds; every subtraction of times is
  guarded by a comparison or follows from an ordering that a test checks; the random scripts
  of `prober_tests` run the loop through 300 schedules of delays, stalls and hang-ups.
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
