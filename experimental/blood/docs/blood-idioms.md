# Blood idioms in this project

How Blood is used here, and what was learned about the language while doing it. Everything
below was checked against the pinned compiler, Blood 0.0.28: either the code is in this
directory and builds, or the fact came from a minimal test. Blood is pre-alpha and its
documents and compiler do not always agree; where they did not, this file says what the
compiler does.

Where to look things up, in the order that proved useful:

1. `~/.blood/toolchains/v0.0.28/share/skill/std.sig`: every signature of the standard library,
   one a line, good for `grep`.
2. `~/.blood/toolchains/v0.0.28/share/guide/*.md`: `effects.md`, `ownership.md`, `testing.md`,
   `packages.md`, `ffi.md`.
3. `blood show NAME` for the source of one item.
4. The upstream source at tag `v0.0.28`, for how the standard library itself does a thing.

## Part 1: how the code is written

### A file is a namespace with a small public face

Each file under `src/` begins with `namespace nfspulse.<name>` and a comment that says what
the file is for and which rules it keeps. There are no imports: other code is named in full
(`nfspulse.rpc.decode_reply`). Items are private unless marked `pub`. Tests live in a sibling
file `<name>_tests.blood` with the same namespace, so they can reach private items without
anything being made public for them.

### Services, not globals: `needs` and `provide`

Code that wants the time, a socket or the terminal does not call the operating system. It
names the service in its signature:

```blood
pub fn probe(move fd: std.os.Fd, plan: Plan, first_xid: u32, mut samples: Vec<Sample>) -> Option<LinkLoss>
    needs { std.sys.Net, std.sys.Poll, std.sys.Clock }
    requires plan.interval_ns > 0
```

The compiler checks the list: a function that reads the clock without saying so does not
build. The program's `main` gets the machine's services by default. A test provides others:

```blood
priv layer World = { std.sim.SimTapeStore, std.sim.SimClockStore, std.sim.SimNetStore, std.sim.NetEnv }

test "a reply one nanosecond after the deadline is a lost probe" {
    provide { World } {
        ...
    }
}
```

This is the main reason the design looks as it does. Pure logic (`schedule`, `flights`,
`xdr`, `rpc`, `summary`) takes time as a number and needs nothing. Logic that must act
(`prober`, `headless`) needs services, and is tested with simulated ones. We did not invent a
service of our own: the standard ones cover the clock, the network, the poller, name
resolution, the process and standard output, and `std.sim` substitutes each of them.

A layer can also wrap the service below it. This one makes the client stall, to test what
happens when nfspulse itself gets no CPU:

```blood
priv layer Stall(from_ns: u64, until_ns: u64): std.sys.Poll needs { std.sys.Poll, std.sim.ClockCtrl, std.sim.NetCtrl } {
    fn wait(mut p: std.sys.Poller, mut out: std.Vec<std.sys.PollEvent>, timeout_ns: std.Option<u64>) -> u64 fails { std.sys.IoError } {
        let ready = std.sys.Poll.wait(mut p, mut out, timeout_ns)?
        ...
    }
    ..
}
```

The `..` passes every other operation through unchanged.

### Failures are in the signature: `fails`, `?`, `catch`, `try`, `??`

A function says what it can fail with, and the compiler checks that too:

```blood
pub fn decode_reply(record: [u8]) -> Reply fails { Malformed }
```

- `expr?` passes a failure of the same type upward.
- `expr catch { cause => fail Other { cause } }` converts it. Each layer converts the failures
  of the layer below at the place it calls down.
- `try expr` turns a failing call into a `Result`, for the one place that handles it.
- `expr ?? default` supplies a value instead.

The probe loop fails with `LinkLoss` from wherever the connection is lost, and exactly one
place handles it:

```blood
match try exchange(fd, mut schedule, timeout_ns, mut link, mut samples) {
    .Ok(_) => .None,
    .Err(loss) => {
        // Every call in flight is lost with the connection.
        ...
        .Some(loss)
    },
}
```

A failure type is a plain enum with a `message()` method that gives the sentence a person
reads. The sentence is made at the edge of the program, not carried through it.

### Ownership: `move`, linear values, `defer`

Parameters are borrowed for reading by default. `mut` borrows for writing, `move` takes the
value. A socket (`std.os.Fd`) is linear: it must be consumed exactly once on every path, and
the compiler refuses a function that could leak it or close it twice. So the function that
owns the connection says so first:

```blood
priv fn converse(move fd: std.os.Fd, ...) -> Option<LinkLoss> needs { ... } {
    defer std.sys.Net.close_quiet(move fd)
    ...
}
```

After that `defer`, the rest of the function borrows `fd` freely, and every way out closes
it.

### Views into reused buffers

`[u8]` is a view: a borrowed run of bytes. The record assembler keeps one buffer for its
whole life and lends each finished record as a view; `decode_reply` returns a `Reply` whose
results are a view into that record. Nothing is copied and nothing is allocated for each
reply, and the compiler's escape analysis refuses any use of a view after its buffer could
have changed.

One consequence shaped the code: a view obtained through a local `std.bytes.Reader` cannot be
returned, because the reader is a local. Cut the view from the borrowed parameter instead:

```blood
let results = record[r.pos()..record.len()]
```

### Contracts where a number must make sense

`requires` states what the caller owes:

```blood
pub fn Schedule.new(timetable: Timetable, start_ns: u64) -> Schedule
    requires timetable.interval_ns > 0
```

It is used for conditions that the caller already guarantees (an interval that the command
line has bounded), not for input from outside, which gets a typed failure.

### Arithmetic traps, and that is wanted

Integer arithmetic is checked: an overflow or an underflow ends the program (exit status
101) instead of wrapping. For a tool whose output is numbers, a wrong latency is worse than a
stop. Where wrapping is the meaning, it is written: `xid.raw.wrapping_add(1)`,
`xid.raw.wrapping_sub(oldest)`. Narrowing conversions (`.to_u32()`) keep the low bits without
a check, so each one here has a comment saying why its value fits or why the low bits are
what is wanted.

### Tests

- A test is `test "a sentence that says what holds" { ... }` beside the code.
- A property test takes a tape of random numbers:
  `test "..." (seed: u64, mut random: std.Tape) { ... }`. It runs on 8 seeds by default,
  `--seeds START:COUNT` for more. On failure the runner shrinks the tape, so **every loop
  in a test must have a fixed bound**: one that depends neither on the tape nor on the code
  under test. We learned both halves from tests that ran for ever instead of failing.
- Tests that provide the simulated host run only as native code, where a property test's tape
  is not available. The random scripts of `prober_tests` therefore use a small generator of
  their own.
- `blood test` remembers the verdicts of unchanged code (`cached=N` in its last line).
  `BLOOD_NO_VERDICT_CACHE=1` runs everything again.
- A test file may have a namespace of its own and export layers to the other test files.
  `watch_tests.blood` does (`namespace nfspulse.watch`); it is compiled for tests only.
- Tests are in the namespace of the file they test, so they can build its private structs
  and call its private functions. The tests use that sparingly: to look at the ledger's ring
  after a run of the loop, for one.

### A test layer that wraps a service

A layer can stand between the code and the layer beneath it, and change one operation:

```blood
priv layer SlowSocket(write_ns: u64, read_ns: u64): std.sys.Net needs { std.sys.Net, std.sim.ClockCtrl, std.sim.NetCtrl } {
    fn send_from(fd: std.os.Fd, tx: std.bytes.Bytes, from: u64) -> u64 fails { std.sys.IoError } {
        let written = std.sys.Net.send_from(fd, tx, from)?   // the layer beneath
        std.sim.Env.advance_ns(write_ns)
        written
    }
    fn recv_upto(fd: std.os.Fd, mut into: std.bytes.Bytes, max_bytes: u64) -> u64 fails { std.sys.IoError } {
        let count = std.sys.Net.recv_upto(fd, mut into, max_bytes)?
        std.sim.Env.advance_ns(read_ns)
        count
    }
    ..                                                       // every other operation passes through
}
```

`provide { SlowSocket(5 * MS, 200_000) } { ... }` around the code under test puts it in
place (`prober_tests.blood`). This is how the tests make the simulated host misbehave at one chosen moment: a
write that takes time, a write that is taken in part, a wait that comes back late. It is
the most useful thing phase A0 learned about Blood, and the reason those cases need no
change to the program.

- Such a layer takes value parameters, as above.
- It can keep state between calls: `let count: std.sync.Shared<std.sync.Mutex<T>> =
  std.sync.Shared.new_mutex<T>(start)` in the layer, and
  `std.sync.Shared.with_mutex<T, R>(count, |mut c: T| -> R { ... })` in an operation.
- It can be part of a composite layer:
  `priv layer World = { std.sim.SimClockStore, ..., nfspulse.watch.WatchedPoll }`.
- Wrapping layers nest, also two of the same service: inside
  `provide { Stall(a, b) } { provide { TwoStalls(c, d, e, f) } { ... } }` a wait goes through
  `TwoStalls`, then `Stall`, then the world beneath.

One caution that cost this phase a wrong conclusion. On the simulated host time passes only
where something makes it pass: in a wait, a sleep, or a layer like the one above. Code
between two clock readings takes no time at all, so a property that holds there may not hold
on a real host, where the processor can be taken away anywhere. A bound on the ledger's size
was derived and tested on that host, and was too small; the test that found the rest holds
the client up between two writes (`StalledWrite`).

### The command line and JSON are derived

`@derive(cli.Command)` on a struct of options gives the parser, the help page and the usage
errors; a type of our own becomes an option value by implementing `cli.Value`.
`@derive(std.Json)` gives the encoder, in declaration order. Both turned out close enough to
the reference's clap and serde output to be made byte-identical with a little work; see
[decisions/0011](decisions/0011-command-line.md) and `experiments/json_tests.blood`.

## Part 2: what the compiler taught us

Each of these cost a failed build or a failed test.

**Failures**

- A `catch` arm binds a name without a type: `catch { cause => ... }`. Writing
  `cause: Type =>` is a syntax error. To handle one type among several, catch them at
  separate calls.
- `try expr` gives `Result<T, E>` only when the expression can fail with exactly one type.
  With two or more, annotate: `let x: Option<T> = try expr`.
- `??` applies to a failing call directly (`f() ?? 0`), not to `try f()`.
  `expr ?? fail E { .. }` is allowed.
- `str.find(x)` fails with `std.NotFound` instead of returning an option:
  `let at: Option<u64> = try text.find(x)`.

**Types and values**

- `@derive(Clone)` is refused on a type without linear fields: such types are clonable
  already.
- A constructor with a leading dot (`.Some(x)`, `.None`) needs an expected type from its
  context. `let x: Option<T> = match ...` gives it one.
- A fixed array `[u8; N]` is not a `Vec<u8>`; `.to_vec()` converts.
- `std.bytes.Bytes` has no `Eq`. Compare `.into_vec()`, or compare hex text.
- `Vec<str>` has no `.join`; use `std.text.join(parts, separator)`.
- `str` has no `.bytes()`; use `text.byte(i)` and `text.len()`.
- A read parameter cannot be moved into the result (`moved_read_param`): take it by `move`,
  or `.clone()` it.
- `std.VecDeque` has no way to change an element in place. For a ring whose entries change, a
  `Vec` with index arithmetic works: `v[i] = x` and `v[i].field = x` are both allowed.
- An attribute value (such as the help footer of a command) must be a string literal, not a
  constant. Set it at run time instead: `cli.with_after_help(spec, HELP_FOOTER)`.

**The standard library**

- `std.sys.Poll.wait` takes its timeout in nanoseconds (`epoll_pwait2`, with a fallback to
  milliseconds on kernels before 5.11), clears its output vector on entry, and returns 0 when
  a signal interrupts it.
- `std.sys.Net.connect` sets `TCP_NODELAY`. `std.sys.Net.send` passes `MSG_NOSIGNAL`, so a
  write to a closed connection fails with an error and no `SIGPIPE`.
- `std.sys.Net` has no call for a socket option it does not already set. `TCP_USER_TIMEOUT`
  needs `std.os.set_option` under the `std.os.Libc` service, and with it `ffi: Ffi {}` in the
  manifest. No C code and no foreign declaration of our own.
- `std.sys.Signals.open([.Int, .Term])` gives a watcher whose `poll_fd` goes into the poller,
  so a signal ends the same wait as a reply does. A client socket is bound before it connects
  with `std.sys.Net.socket`, `bind` and `connect_fd`. `std.sys.Stdio` has `eprintln` and
  `write_out` (no line break added), and no `println`.
- `std.os.args()` does not include the program's name.
- `std.sys.Clock.sleep` cannot fail. `std.sys.Clock.now()` is the monotonic clock in
  nanoseconds; `std.sys.Clock.wall()` is the wall clock.
- There is a `std.sys.Clock.Fixed` layer but no `std.sys.Process.Fixed`; use
  `std.sys.Process.Test`.
- In the simulation, a network delay applies to `shutdown_write` too, so a simulated server
  can hang up at a chosen moment. Simulated addresses are IPv4.
- First-party packages (`terminal`, `tui`, ...) are named with `source: .Blood` and locked with
  `blood pkg lock`. With the toolchain installed, `blood pkg lock --offline` resolves them
  without the network.

**Layers** (phase A0)

- A layer of a service that parallel workers may call (`Poll`, `Clock`, `Net`) cannot ask
  for `std.test.Asserts` (`layer_service_mismatch`). To fail a test from inside such a
  layer, call a function with a contract that the bad state breaks:
  `priv fn the_clock_moved(still_waits: u64) requires still_waits < LIMIT {}`. The test ends
  with `blood trap: requires_violation` and a backtrace.
- A function that is not an entry point may `provide` a wrapping layer only if it holds the
  service that the layer wraps (`service_wiring`). A test does not hold `std.sys.Poll`, so a
  helper called from a test cannot provide a world that wraps the poller. Provide the world
  in the test itself, and let the helper name the services in its `needs`.
- `std.sim.ClockCtrl.set_step(ns)` makes every reading of the clock advance it by `ns`;
  `peek_ns()` reads without advancing. With a step, two readings are never equal, which
  shows whether code reads the clock once or twice.
- On the simulated clock a sleep of zero and a poll with a timeout of zero end where they
  began. A loop that is wrong about what it waits for spins there for ever; the tests'
  watchdog is for that ([decisions/0013](decisions/0013-liveness-watchdog.md)).

**Types and values, continued**

- `u64` has no `abs_diff`. Compare both ways round.
- A value used in `assert x == .Some(value)` is moved by it. Build it again to use it after.
- `std.bytes.Bytes.consume(n)` moves what is left to the front and keeps the capacity, so a
  buffer that is filled and consumed in turn does not grow with the length of the stream.
  `Bytes` has no way to ask for its capacity.
- `std.sys.IoError` has a `kind` (`.WouldBlock`, `.BrokenPipe`, `.TimedOut`, ...) whose
  `message()` is the C library's sentence without a number: `"Broken pipe"`,
  `"Resource temporarily unavailable"`.

**The tools**

- `blood build ENTRY -o PATH` prints a linker warning about `-z nopack-relative-relocs` on
  this system. It is harmless.
- A property test that loops for ever was not stopped by the runner, with or without
  `BLOOD_TEST_TIMEOUT_MS=5000` (observed with a generator that never ended on a shrunk tape).
  `scripts/mutation-check.py` therefore applies a time limit of its own.
- A native test that does not end is stopped by the runner after 30 seconds
  (`case timed out after 30000 ms`). The message says nothing about where the test was
  stuck, and each such test costs its 30 seconds.
- `@budget(max_steps: N)` on a function traps after N steps (`step_budget_exceeded`). Not
  used here: it needs a number for each test.
- `blood test --release` runs the tests as an optimized build.

## Part 3: what we chose not to use

- **A service of our own for events or samples.** One caller and one consumer do not need an
  abstraction; a `Vec` passed by `mut` does the job in milestone 1. If milestone 2 gives the
  samples several consumers, a service is the natural form, and that is the time to add it.
- **Tasks and channels.** They work (see `experiments/tasks_tests.blood`), and one connection
  does not need them. Milestone 2 decides, with measurements.
- **`verify`'s model checking.** The state space of one connection is covered by the
  simulated scenarios and the random scripts. It becomes interesting for the reconnecting
  state machine of milestone 2.
- **FFI.** None in the product.
