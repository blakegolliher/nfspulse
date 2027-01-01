# Feasibility: what milestone 0 established

Milestone 0 asked whether Blood 0.0.28 can carry nfspulse at all, before any of it was
built. This document has the findings: the experiments and what they showed, the inventory of
native packages, and the assessment of Linux as the platform. The experiments themselves are
in [`experiments/`](../experiments/README.md). It is a record of that milestone. Where a later
phase settled something, a line says so.

**Summary.** Nothing was found that blocks milestones 1 to 5. Two things are open for
milestone 6: a static binary (not verified) and kernels before 5.11 (a millisecond fallback
in the poller). One capability needs the foreign-call service: `TCP_USER_TIMEOUT`.

The development machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest
with 2 CPUs. During all measurements below one of the two CPUs was fully used by an unrelated
long-running process, so every timing figure here is from a machine that was not idle.

## 1. Experiments

### Monotonic time and waiting for a deadline (`timing.blood`)

The question behind the whole product: when a thread waits for a moment fixed in advance, how
late does it wake? The program walks an absolute timetable and waits for each slot in three
ways, then prints how late each wake-up was.

Three runs of 500 slots each, 2 ms apart. Lateness of the wake-up in microseconds:

| Way of waiting | Median | 99th percentile | Largest |
| --- | --- | --- | --- |
| `std.sys.Poll.wait` with a nanosecond timeout | 80 to 93 | 1,507 to 3,555 | 3,605 to 11,124 |
| `std.sys.Clock.sleep` | 79 to 99 | 1,000 to 2,872 | 2,196 to 5,056 |
| Spinning on the clock | 0 | 2,747 to 4,222 | 6,523 to 8,220 |

The clock's smallest observed step was 20 to 30 ns.

How to read this: the median is what the waiting costs, about 0.08 ms, well inside the 1 ms
after which a send counts as late. The tails are the machine's and not the method's: even
the loop that never gives up the CPU was held up for milliseconds, because the two CPUs were
shared with another busy process. A quiet machine is needed to say anything about tails; no
such machine was available.

`std.sys.Clock.now()` is `CLOCK_MONOTONIC` in nanoseconds, the clock Rust's `Instant` uses.
`std.sys.Poll.wait` takes a nanosecond timeout (`epoll_pwait2`), which is what the prober
uses; `std.sys.Clock.sleep` has microsecond resolution.

How the two programs compare as senders is measured at the server, not here: see "send
punctuality" in [validation-m1.md](validation-m1.md).

### A TCP connection with several calls outstanding (`tcp.blood`)

A hand-written NFSv3 NULL prober against the reference's fake server: connect, send on a
timetable, never wait for a reply before the next send, match replies by XID, expire at a
deadline. It also sets `TCP_USER_TIMEOUT`.

- 200 of 200 calls answered against a server that answers at once.
- With replies slower than the interval, up to 4 calls were outstanding together and all were
  answered.
- With replies slower than the timeout, 50 of 50 were lost, each at its deadline.
- `std.os.set_option(fd, IPPROTO_TCP, 18, ms)` succeeded. It needs the `std.os.Libc` service
  and `ffi: Ffi {}` in the manifest.
- Against a server that fragments its replies the experiment stops with exit status 101:
  its simple parser underflows, and Blood's arithmetic is checked. A known limit of the
  experiment, not of the product.

### Substituting the clock, the network and the poller (`sim_tests.blood`)

The reading and waiting code of the TCP experiment, unchanged, run on `std.sim`'s simulated
host. Three tests: a reply delayed by the simulated network is measured to the nanosecond; a
wait with nothing to read ends exactly at its deadline; a peer that closes is seen as a read
of nothing. No socket is opened and no time passes.

This is the result the design of the product rests on
([decisions/0005](decisions/0005-effects-and-simulation.md)).

### Tasks, channels and cancellation (`tasks.blood`, `tasks_tests.blood`)

Four tests: a scope joins its tasks and returns their results; cancelling a scope wakes a
task that is blocked on a channel nobody writes to; a deadline cancels the work under it and
says so; two tasks that sleep overlap.

`tasks.blood` measured, with a pool two threads wide: a task that sleeps until a fixed moment
wakes a median of 88 microseconds late (99th percentile 1.7 ms, on the same busy machine); a
message handed to a task on another thread arrives after a median of 6 microseconds (99th
percentile 0.1 ms).

Structured concurrency works. Milestone 1 does not use it; milestone 2 decides
([decisions/0008](decisions/0008-concurrency-model.md)). Settled in phases A1 and A2: one
reactor for the endpoints, and a plain thread behind a bounded channel for each output stream
([decisions/0015](decisions/0015-output-isolation.md)).

### JSON (`json_tests.blood`)

`@derive(std.Json)` writes fields in declaration order, compactly, with unsigned 64-bit
numbers in full. A line of the reference's `--json` output is reproduced byte for byte,
including the two keys that are absent without `--export`. `metadata_ns`, which is absent
without an export and `null` with an export that has no figure yet, is an
`Option<Option<u64>>` with `@std.Json(omit_empty)`. Four tests.

### The command line

No separate experiment: the product's `options.blood` is the evidence. See
[decisions/0011](decisions/0011-command-line.md).

### Signals (`signals.blood`)

`std.sys.Signals.open([.Int, .Term])` returns a watcher with a descriptor for the poller. The
experiment registers it, waits, and is sent each signal from outside: both arrive as events,
and the program then runs its own code and exits with status 0. So the reference's "print
the summary when interrupted" can be done natively, inside the same wait as the sockets. Since
phase A2 the program does, and watches for SIGHUP too, which the reference also handles.

### Binding before connecting (`bind.blood`)

`std.sys.Net.socket`, `bind`, `connect_fd` and `local_port`: the experiment bound a chosen
source port (40123), connected to the fake server, and the kernel reported that port. A port
below 1024 needs root or `CAP_NET_BIND_SERVICE`, as for the reference; that part was not run.

### A write to a full send buffer (`sendfull.blood`, phase A0)

The prober writes each call with one write on a non-blocking socket and ends the connection
if the socket takes less than the whole call. The tests show that on the simulated host,
where a test layer decides what a write reports. What a real socket reports was the open
half. The experiment listens on loopback, connects, never reads, and writes NULL calls of
44 bytes until one is not taken whole. Three runs in a row on this machine (Linux 5.14; an
earlier run had a write that took 32 of 44 bytes):

```
after 60231 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
after 60476 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
after 60627 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
```

So both cases the prober provides for do happen: a count below the length, and then a
failure of kind `WouldBlock`. `std.sys.Net.send_from` passes both on as they are, and does
not wait or retry on its own. About 2.6 MB of calls fit in the two buffers of a loopback
connection first, which is why no comparison with a fake server had ever met the case.

### The terminal package (`term/`)

A package of its own that depends on `terminal` with `source: .Blood`. `blood pkg lock
--offline` resolved it without the network and pinned `terminal`, `ansi` and `ui.tokens` at
the toolchain's commit with their hashes. One test draws a sparkline into a
`terminal.Grid`, cell by cell and in colour, reads the cells back, and checks that the glyphs
of the reference's display (`▶ · │ ─` and the eight block heights) each take one cell.

Not tried: a real terminal, input, resizing, restoring the terminal on exit. Milestone 5.

### Static linking

Not verified.

- `blood build` links dynamically against glibc: `build/nfspulse` needs `libc.so.6` and the
  dynamic loader.
- The compiler lists `x86_64-unknown-linux-musl` as a target for executables. Building for it
  failed here with: `missing musl CRT or static libc for x86_64-unknown-linux-musl: install
  musl-dev (Debian/Ubuntu) or set BLOOD_MUSL_SYSROOT to a musl sysroot containing
  usr/lib/x86_64-linux-musl/crt1.o and libc.a`.
- This machine has no musl package. A sysroot put together from the files that ship with
  Rust's musl target (`crt1.o`, `libc.a` and the rest, copied to the path named in the
  message) was refused with the same message; the compiler checks more than those two files.

What milestone 6 needs: a real musl sysroot (from a distribution's `musl-dev`, or built from
musl's source), and then a test that the static program resolves names, since name
resolution is where static linking usually differs.

## 2. Inventory of native packages

### What the product uses

Only the standard library, which ships with the compiler. No package, no foreign code.

| Need | Standard library | Used in |
| --- | --- | --- |
| Byte buffers and cursors | `std.bytes.Bytes`, `std.bytes.Reader` | `xdr`, `rpc` |
| Monotonic and wall clock | `std.sys.Clock` | `prober`, `headless` |
| TCP sockets | `std.sys.Net` | `prober`, `headless` |
| Waiting on sockets with a deadline | `std.sys.Poll` | `prober` |
| Name resolution, IP addresses | `std.sys.Dns`, `std.sys.IpAddr`, `std.sys.SocketAddr` | `headless` |
| Process identifier | `std.sys.Process` | `headless` |
| Standard output and error | `std.sys.Stdio` | `headless`, `main` |
| Command line | `cli` (`@derive(cli.Command)`) | `options` |
| Text | `std.text`, `str` methods | `options`, `summary` |
| Simulated host, for tests | `std.sim` | `prober_tests`, `headless_tests` |
| Hex, for test vectors | `std.enc` | `reference_vectors_tests` |

### What later milestones can use

| Need | Native candidate | State |
| --- | --- | --- |
| JSON Lines (M4) | `std.json` | Tried; reproduces the reference's line |
| Signals (M2, M4) | `std.sys.Signals` | Tried |
| Non-blocking connect for the handshake probe (M2) | `std.sys.Net.connect_start`, `connect_finish` | In use: for the RPC connections since phase A1, for the handshakes since phase A2 |
| Tasks, scopes, channels (M2, if needed) | `std.tasks`, `std.sync.Channel` | Tried |
| Source port below 1024 (M3) | `std.sys.Net.socket`, `bind`, `connect_fd` | Tried with an unprivileged port |
| Host name for AUTH_SYS (M3) | `std.sys.Env.hostname()` | Found, not tried |
| Effective uid and gid (M3) | none found in `std.sys`; `/proc/self/status` can be read, as the reference does | Not tried |
| Terminal UI (M5) | `terminal` (grid, diffing encoder, keys, a wait with a deadline); `tui` (widgets) on top | `terminal` tried without a tty |
| Model checking (M2) | `verify` | Not tried |
| Ignoring a closed pipe on standard output (M4) | `std.sys.Process.ignore_sigpipe`, `std.sys.Stdio.write_out_no_sigpipe` | Found, not tried |

### What has no native answer

| Need | Finding |
| --- | --- |
| `TCP_USER_TIMEOUT` | No call in `std.sys.Net`. `std.os.set_option` under the foreign-call service works ([decisions/0009](decisions/0009-tcp-user-timeout.md)) |
| HDR histogram | No package. `metrics` has Prometheus histograms and `sketch` has KLL sketches; neither gives the reference's three significant digits. To be implemented or decided in milestone 4 |
| Static linking | See above |

The first-party catalogue (`blood pkg search`) has 128 packages, 54 of them marked
early. Apart from those named here, none bears on nfspulse.

## 3. Linux as the platform

nfspulse is a Linux program, in Rust and in Blood. What the Blood toolchain does on Linux,
compared with what the reference needs:

| Need of the reference | Blood 0.0.28 on Linux | Assessment |
| --- | --- | --- |
| A monotonic clock in nanoseconds | `CLOCK_MONOTONIC` | Same clock |
| Waiting on sockets with a nanosecond timeout | `epoll_pwait2`, Linux 5.11 and later; millisecond fallback before | **Gap on old kernels** (risk R4). The reference uses `ppoll`, which works everywhere |
| Non-blocking TCP, `TCP_NODELAY` | Yes; `connect` sets `TCP_NODELAY` | Same |
| No `SIGPIPE` from a write to a dead connection | `send` passes `MSG_NOSIGNAL` | Same effect |
| `TCP_USER_TIMEOUT` | Through `std.os.set_option` and the foreign-call service | In use since phase A2, with `ffi` in the manifest |
| A source port below 1024 | `bind` before `connect_fd` | Possible |
| Signals as events | `signalfd` behind `std.sys.Signals` | In use since phase A2, and tidier than a handler thread |
| Name resolution | `std.sys.Dns.resolve`, the C library's resolver | Same resolver as the reference built against glibc; differs from its static musl release |
| Threads | `std.tasks` pools, `std.sys.Thread` | Two plain threads since phase A2, one for each output stream |
| A static binary that runs on any x86-64 Linux | Dynamic glibc by default; musl target unverified | **Open** (risk R5) |
| IPv6 | Addresses and sockets exist; the simulation is IPv4 only | Real-socket tests needed (risk R9) |

Size of the programs on this machine, for orientation only, since one is dynamic and the
other is not the reference's static release build: `build/nfspulse` (Blood, dynamic,
milestone 1 only) is 1.0 MB; `build/reference/release/nfspulse` (Rust, dynamic glibc, the
complete program) is 2.0 MB. No conclusion is drawn from this.
