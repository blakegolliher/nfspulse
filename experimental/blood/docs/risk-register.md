# Risk register

What may make this experiment fail or mislead, how likely that looks today, what is done
about it, and what would show that the risk has come true. Reviewed at the end of each
milestone. Last review: end of milestone 1.

Likelihood and impact are each low, medium or high. Evidence is in
[feasibility.md](feasibility.md) unless another place is named.

## Open

### R1. The toolchain changes under us

Blood is pre-alpha. Version 0.0.29 came out on the day milestone 1 was finished on 0.0.28.

- Likelihood high, impact medium.
- **Done about it:** the version is pinned in `package.blood`; `scripts/build.sh` refuses
  another; experiments lock their packages by commit and hash. An upgrade is a decision of
  its own, made between milestones, and is accepted only when the whole suite, the mutation
  check and both comparisons pass again.
- **Would show as:** a build or a test that fails after an upgrade; a changed help page
  (the tests hold it byte for byte).

### R2. A test passes on the simulated host and the real program is wrong

The simulated clock stands still while code runs. A test can therefore prove what the loop
does with a reply that arrives at a given nanosecond, and cannot prove that the clock is read
at the right place between two system calls, or what a real kernel does.

- Likelihood medium, impact high: this is the measurement itself.
- **Done about it:** `scripts/compare-probe.py` runs the real program against a real socket
  and compares what the server saw and what was reported with the reference, in ten server
  behaviours. The position of the two clock readings is a review item (see the handoff).
- **Still missing:** a comparison against a real NFS server over a real network, and a run
  under CPU pressure. Both are planned for milestone 2, when there is a full prober to
  compare.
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

- Likelihood medium, impact high for publication (milestone 6 and 7), none before.
- **Done about it:** recorded with the exact error in feasibility.
- **Would show as:** `scripts/build.sh` output failing to start on an older distribution.

### R6. `TCP_USER_TIMEOUT` needs the foreign-call service

The standard library sets no socket option that it does not already know.

- Likelihood certain if the option is kept, impact low: one call of `std.os.set_option`
  under the `std.os.Libc` service, shown to work in `experiments/tcp.blood`. It needs
  `ffi: Ffi {}` in the manifest, and no C code of our own.
- **Done about it:** [decisions/0009](decisions/0009-tcp-user-timeout.md), proposed for
  milestone 2 with the conditions the brief sets for foreign code.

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
  whole program is compared with the reference; 92 planted defects must each fail a test;
  and the work stops for an independent review after each milestone.
- **Would show as:** a review finding that no test catches. Each such finding gets a test
  before a fix.

### R11. The command line's text depends on rewriting the library's output

To match clap's words, `options.blood` replaces parts of the text that Blood's `cli` library
produces (`as_the_reference_says`). A new library version can change that text.

- Likelihood medium, impact low: `options_tests` holds the help page and the errors byte for
  byte, so a change fails a test instead of reaching a user.

### R12. Performance on the development machine says little

It is a virtual machine with two CPUs, and during this milestone one of them was fully used
by an unrelated process. Tail latencies and wake-up lateness are noisy.

- **Done about it:** no performance claim is made. Numbers are reported with the machine's
  state. Milestone 6 needs a quiet machine with more cores.

### R13. A trap ends the program

Checked arithmetic turns an overflow into exit status 101. That is the wanted behaviour for
wrong arithmetic, and it is also a way for a rare input to stop a long-running monitor.

- Likelihood low, impact medium.
- **Done about it:** all times are unsigned 64-bit nanoseconds; every subtraction of times is
  guarded by a comparison or follows from an ordering that a test checks; the random scripts
  of `prober_tests` run the loop through 300 schedules of delays, stalls and hang-ups.
- **Would show as:** exit status 101. `experiments/tcp.blood` shows one (a disposable
  program that traps on a fragmented reply); the product's assembler has tests for it.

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
