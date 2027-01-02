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
priv layer World = {
    std.sim.SimTapeStore, std.sim.SimClockStore, std.sim.SimNetStore, std.sim.NetEnv,
    nfspulse.watch.WatchedPoll, nfspulse.watch.WatchedClock,
}

test "a reply one nanosecond after the deadline does not change the loss" {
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

A value that holds a socket is linear too, and so is a vector of such values. An endpoint
of the reactor owns its connection in an enum, and the reactor owns its endpoints:

```blood
priv enum Link {
    Down
    Connecting { fd: std.os.Fd, give_up_ns: u64 }
    Up { fd: std.os.Fd }
}

priv fn Endpoint.swap_link(mut e: Endpoint, mut poller: std.sys.Poller, move next: Link) needs { std.sys.Net, std.sys.Poll } {
    let old = std.mem.replace(mut e.link, move next)
    match move old {
        .Down => {},
        .Connecting { fd, .. } => e.shut(mut poller, move fd),
        .Up { fd } => e.shut(mut poller, move fd),
    }
}
```

There is one function through which a link changes, because the compiler refuses every
other way of writing to `e.link`: an assignment would discard the socket that is there. The
socket of the link before goes to `shut`, which takes it off the poller, closes it and
raises the endpoint's connection number, and no path can forget any of the three.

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

A contract also guards a state that the program's own logic must never reach, where going on
would be worse than stopping. The reactor's loop is paced by the wait of each turn, and the
wait needs a moment to wait for. A turn that has endpoints with work ahead and no such
moment would come back at once, and the loop would spin on a whole processor in silence:

```blood
pub fn Reactor.turn(mut r: Reactor, mut out: Vec<nfspulse.endpoint.Event>)
    needs { std.sys.Net, std.sys.Poll, std.sys.Clock }
{
    r.work(mut out)
    a_moment_to_wait_for(r.wake_ns.is_some() || !r.has_something_ahead())
    r.attend(mut out)
}

priv fn a_moment_to_wait_for(found: bool) requires found {}
```

The mutation check plants the defects that lead there (a wake-up time that forgets the next
deadline, or the end of an attempt to connect), and the tests fail at this line at once
instead of running into the test runner's time limit.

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

- It can let simulated servers act in a run whose loop the test does not see: the servers sit in
  a `Shared<Mutex<Vec<Host>>>`, and the layer has them serve at the start of every `Poll.wait`
  (`nfspulse.host.Attended`). What is linear in there is let go of with
  `Shared.release_mutex_with(move hosts) { move all => ... }`.
- A function that is not a test cannot provide the layers of the simulated world. It names the
  services in its `needs`, and the test provides the world around the call.

One caution that cost this phase a wrong conclusion. On the simulated host time passes only
where something makes it pass: in a wait, a sleep, or a layer like the one above. Code
between two clock readings takes no time at all, so a property that holds there may not hold
on a real host, where the processor can be taken away anywhere. A bound on the ledger's size
was derived and tested on that host, and was too small; the test that found the rest holds
the client up between two writes (`StalledWrite`).

One more, from phase A2. The simulated clock also stands still while the program *works*. A reactor that gives up fifteen hundred calls in one turn and one that
takes six turns for them are the same to it. A test about the amount of work in a turn has
to charge for it: it advances the clock by a price for each event the program reports
(`play_at_a_cost` in `reactor_a2_tests.blood`), and only then does a neighbour's latency show
who held up whom.

### A service of our own for the one foreign call

`TCP_USER_TIMEOUT` is set by `std.os.set_option`, which needs `std.os.Libc`. If the endpoint
called it directly, that service would stand in the signature of everything above the endpoint,
and every simulated test would need it. So there is a service of one function with two layers
(`sockopt.blood`):

```blood
pub service nfspulse.sockopt.UserTimeout default nfspulse.sockopt.Live {
    fn set(fd: std.os.Fd, timeout_ms: u32) fails { std.sys.IoError };
}
```

The program gets `Live`, the only code that names `std.os.Libc`. The tests provide a layer that
takes any value, or one that writes down what it was asked.

### A thread behind a bounded channel

The two output streams are written by threads (`outbox.blood`), and the pattern is short: a
`std.sync.Channel<str>` with a capacity, `lines.with_receiver { queue => std.sys.Thread.spawn(queue.share(), ...) }`
to give the thread its end, `try_send` on the side that must not wait, `recv` in the thread
until the channel is closed, and `Thread.join` once `is_finished()` says it will not block. It is a
plain thread and no task, because a scope joins its tasks and this one may have to be left
behind ([decisions/0015](decisions/0015-output-isolation.md)).

With one producer, `len()` followed by `try_send` is safe: the consumer only makes room. That
is how the last place of the queue is kept for the last line.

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

**Linear values in structures (phase A1)**

- Assigning to a place that holds a linear value is refused: `linear_not_consumed:
  overwriting e.link would discard its unconsumed linear value`. Take the old value out with
  `std.mem.replace(mut place, move next)` and consume it. Plain data that changes often (the
  time of the next attempt to connect) is better kept beside the linear enum than inside it,
  where every change would need a replace.
- A vector of linear values is made with `Vec.new_linear<T>()` and filled with
  `push_linear(move x)`. An element can be borrowed by index for a method call
  (`v[i].send_due(...)`). The vector is consumed with
  `Vec.drain_with(move v) { move x => x.close() }`.
- `if x is .Some(v) { ... }` borrows `v`. To take a linear value out of an `Option` or a
  `Result`, use `match move x { .Some(v) => ..., .None => {} }`; moving out of the borrowed
  `v` is a `view_escapes` error.
- A linear local must be consumed on every way out, `?` included. `defer value.close()`
  right after it is made does that and leaves the value usable until then. Where the way
  out needs the value itself (a socket to hand over or to close first), `try` the call and
  `match` its result.
- `let .Up { fd } = e.link else { return }` borrows the socket while the fields beside it
  (`e.assembler`, `e.request`) are changed. The loan ends with the last use of `fd`.
- A layer cannot hold a linear value in its state: the layer could not be discarded when
  its `provide` ends. A test layer that must keep a simulated server's socket open lets go
  of the descriptor with `std.os.into_raw(move fd)`, which consumes the value without
  closing the socket. The simulated host is gone with the test.
- `std.mem.size_of<T>()` gives the bytes of a value, and `std.perf.heap_bytes()` and
  `std.perf.heap_allocs()` what the allocator has handed out so far. A test can hold a
  capacity figure of a document to the program with them (`capacity_tests.blood`). For a
  vector of 48-byte seats the allocator counted eight bytes more than the seats.
- A constant cannot be a slice of strings (`priv const LINES: [str] = [...]` is a
  `view_escapes` error). Use the lines where they are needed, or a function that returns a
  `Vec<str>`.
- A struct can be built from another with `Setup { staggered: false, ..setup(10, 200, 100) }`.

**The network and the poller (phase A1)**

- `std.sys.Net.connect_start(addr)` returns `std.os.TcpConnectStart`: `Connected { fd }` or
  `InProgress { fd }`, in both cases a non-blocking socket, and on a failure no socket at
  all. An attempt in progress is registered for `.Writable`; when the poller reports it,
  `connect_finish(fd)` says whether the connection stands, and leaves the socket open
  either way.
- A poller token is a `u64` that the program chooses (`std.sys.Token { raw }`). Two values
  are the library's: `WAKE_TOKEN` (the highest) and `WAKE_CHANNEL_TOKEN`. The kernel may
  still deliver an event for a socket that was closed after the wait returned, and a new
  socket can get the number of the closed one. The reactor's tokens therefore carry the
  endpoint's position and a connection number that goes up with every socket the endpoint
  closes, and an event with another number is dropped.
- `std.sys.Stdio` has `eprintln` and `write_out`, and no `println`.
- `std.sys.IoKind` has no case of its own for a refused connection. `message()` still gives
  the C library's words, "Connection refused".

**The simulated network, continued (phase A1)**

- A simulated connection to an address where a socket listens is there at once
  (`Connected`), and to one where nothing listens is refused at once. With
  `std.sim.NetFaults { base_delay_ns }` set around `connect_start`, the attempt is
  `InProgress` and ends after that delay.
- The bytes of a simulated stream arrive in the order they were written, whatever delay
  each write was given: a later write with a shorter delay does not overtake an earlier
  one. A test of replies out of order must write them in the order they are to arrive.
- Closing a simulated socket ends the connection at once for the other end, also when a
  `shutdown_write` with a long delay came before.
- `accept_nonblocking` fails when no connection waits; a test accepts after the program has
  started its attempt, not before.
- A layer can take numbers and enums as parameters (`Stall(from_ns: u64, until_ns: u64)`).
  A `Poll` layer may add events of its own to what the wait reports.
- A layer that wraps `std.sys.Clock.now` can move the simulated clock after giving a
  reading, which puts a stall between two readings of one turn where neither a wait nor a
  write is (`HeldAfterReading` in `prober_tests.blood`).
- When two layers wrap the same function, the one provided nearest to the program is asked
  first.
- A layer can take a shared value as a parameter
  (`CountedNet(traffic: std.sync.Shared<std.sync.Mutex<Traffic>>)` in `watch_tests.blood`),
  and a function that holds a service can provide a layer around single calls of its own
  (`provide { CountedNet(traffic) } { reactor.work(mut out) }`). Together they let a test
  count what the program does to the network from outside the program. The shared value is
  linear where it is made: `defer std.sync.Shared.release_mutex(move traffic)` right after.
- The simulated network keeps no count of bytes that a test could read; a layer has to
  count them.
- `std.sys.Net.recv_upto` and `send_from` are the two calls every byte goes through, so a
  layer that wraps them sees all traffic; one that fails a chosen read with
  `std.sys.io_of(104, "")` (a reset), `std.sys.io_of(4, "")` (interrupted, which
  `IoError.is_interrupted()` recognises) or `std.sys.IoError { kind: .WouldBlock, path: "" }`
  tests what the program does with each (`FailedRead` in `prober_tests.blood`).

**Types and values, continued**

- `u64` has no `abs_diff`. Compare both ways round.
- A value used in `assert x == .Some(value)` is moved by it. Build it again to use it after.
- `std.bytes.Bytes.consume(n)` moves what is left to the front and keeps the capacity, so a
  buffer that is filled and consumed in turn does not grow with the length of the stream.
  `Bytes` has no way to ask for its capacity.
- `std.sys.IoError` has a `kind` (`.WouldBlock`, `.BrokenPipe`, `.TimedOut`, ...) whose
  `message()` is the C library's sentence without a number: `"Broken pipe"`,
  `"Resource temporarily unavailable"`. `IoKind` has no variant for an interrupted call;
  `IoError.is_interrupted()` asks for it, and is true for `std.sys.io_of(4, "")`.
- A struct can be built from another with a few fields changed:
  `Setup { staggered: false, ..setup(10, 200, 5) }`.
- An `assert` on a comparison of two numbers prints both (`3400000 != 3300000`). One on a
  comparison of two vectors does not, so while a new test's expectation is being worked
  out, compare the elements one by one.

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

**Threads, channels and signals (phase A2)**

- The closure of `std.sys.Thread.spawn` takes its argument and nothing else: it cannot capture
  a local. What it needs goes in the argument, and what cannot (here, which stream to write)
  gets an entry of its own.
- A thread that is spawned under a layer with state or with a parameter is refused
  (`worker_violation: a dedicated thread cannot reach a layer with state`). Stateless layers
  such as `Stdio.Null`, `Stdio.BrokenPipe` and `Threads.Denied` are fine. So a thread's work
  can be tested against a stream that takes everything or nothing, and against one that is
  slow only with a real pipe.
- `std.sys.Thread.spawn` gives the argument back when it fails (`SpawnError { arg, error }`).
  The receiver in it is linear and must be released.
- A thread inherits the blocked signals of its creator. Open `std.sys.Signals` before the first
  thread, or the signal may be delivered to a thread that does not expect it, which ends the
  program.
- `Signals.open` blocks its signals, and a blocked signal is delivered to the descriptor even
  if the program was started with it ignored. That is how SIGHUP arrives under `nohup`.
- `std.sys.Stdio.write_out_no_sigpipe` and `write_err_bytes_no_sigpipe` report a reader that
  has gone as an error, and the process gets no SIGPIPE.
- `Signals.Test.inject(signal)` and `is_watching(signal)` belong to the test layer of the
  service.

**Failures and matches, continued (phase A2)**

- `if try f() is .Err(cause)` does not bind `cause`. Bind the result with `let` first, and
  `if result is .Err(cause)` does.
- `try` wraps a call that fails with exactly one type. For two, annotate, or catch one of
  them nearer to the call.
- A `catch` that no failure can reach is an error (`unreachable_catch_arm`), and so is a
  failure that nothing handles (`unhandled_failure`). Between them they say exactly what a
  call can do, which differs between the real service and a test layer.
- `.None` needs an expected type also as the value of a `match` arm. Annotate the `let`.

**Visibility (phase A2)**

- A `priv` item is for its file and, by its bare name, for the other files of its namespace. A
  private *method* (`priv fn T.f`) is for its file alone. Two test files of one namespace
  that share a fixture need plain private functions around its methods.
- A `priv` field can be read anywhere in the package, and written only in its namespace.

**Values and ownership, continued (phase A2)**

- A view of one field of a vector's element and a `mut` of another field of the same element
  are refused together (`live_view`), though both are allowed on a struct that is not in a
  vector. Do the work in a method of the element, where they are fields of one parameter.
- There is no `std.mem.forget`. A linear value is consumed by a function that takes it, or not
  at all.
- `std.mem.take(mut place)` moves a vector out and leaves an empty one. A table of chunks
  moves its chunks that way without copying a seat.

**The simulated network, continued (phase A2)**

- A connection attempt stays in the listener's queue until somebody accepts it, also after the
  client has closed its end. A test that counts sockets at the end has to let its servers run
  once more.
- `std.sim.NetCtrl.reset_socket(raw_fd)` resets a connection, and takes with it what was
  written and has not arrived.
- Descriptor numbers are given out again from the lowest free one, as on Linux. Tests of stale
  events rely on that.
- A layer with state counts from zero each time it is provided. Provided in two places around
  two calls, it is two layers. Provide it once around the whole run.
- `std.sys.test_poll_set_interrupted(mut p, true)` makes `Poller.was_interrupted()` true, which
  is how a test layer plays a wait that a signal cut short.

**Found in the program and worth knowing as a user of the language (phase A2)**

- Checked arithmetic is a trap also where a figure is only a statistic. A sum of times that can
  overflow in days ends the program in days. `saturating_add` says what is meant.
- On a kernel with transparent huge pages set to `always`, the stack of a thread may get one
  page of 2 MiB or not, depending on its address. Two runs of one program then differ by
  2 MiB of resident memory.
- Blood compiles its output with Clang, and needs version 16 or newer. Ubuntu 22.04 ends at 15.

**Testing the end of a program (phase A2.1)**

- Service layers can be provided in a `test` or in `main`, and not in a helper function. A helper
  states what it `needs`, and each test provides it.
- `Signals.Test.wait` returns at once and does not move the simulated clock. A loop that waits
  for a signal with a limit then never gets there. The layer `Told` in `headless_tests.blood`
  sleeps on the simulated clock first.
- `Process.Test.exit` returns and leaves no trace. The layer `SaysItsEnd` prints the status to the
  captured output, so that a test can see which exit was taken.
- `std.sys.Clock.sleep` takes a `Duration`. `std.time.nanos(n)` makes one of a `u64`.
- A private method (`priv fn Type.method`) is for its file alone, also when the test file shares
  the namespace. A private function is visible there.
- `std.Tape` has `pick(n)` for a number below `n`.
- `std.sys.Net.write` sends with `MSG_NOSIGNAL`, so a write to a connection that the peer has closed
  is an error and no SIGPIPE. For standard output there is `write_out_no_sigpipe`.

**Written for the metadata path (phase B1)**

- A closure that captures something cannot be stored in a local, and neither can one whose
  parameter is `mut` or that fails. `let f = |x| ...` works without a capture. What would be a small
  local helper elsewhere is a private function here.
- Literals in a list, a tuple or a local that changes later need their suffix (`[3u64, 5, 7]`,
  `let n = 0u64`), unless something else says the type.
- `contract` clauses may call plain functions only.
- A named constant is no pattern. `x if x == LIMIT` is.
- `(try f()) is .Ok(x)` needs its parentheses.
- There are no type aliases, and `u64` has no methods `min`, `max` and `clamp`: `std.num` has them as
  functions. `f64` has the methods.

**Written for the JSON lines (phases B2 and B3)**

- `std.sys.Stdio.BrokenPipe`, the layer for a reader that has gone, breaks standard output only.
  Standard error goes on.
- A property test says the most where two ways to one result exist: the percentile of a window is
  compared with that of a sorted list, whatever the latencies.

## Part 3: what we chose not to use

- **A service of our own for events or samples.** One caller and one consumer do not need an
  abstraction; a `Vec` passed by `mut` does the job.
- **Tasks and scopes.** They work (see `experiments/tasks_tests.blood`) and were evaluated in
  three places. For endpoints: one reactor does without them, and the owner has retained it
  ([decisions/0008](decisions/0008-concurrency-model.md)). For output: a scope would wait for
  a writer that is stuck ([decisions/0015](decisions/0015-output-isolation.md)). For signals:
  the descriptor in the poller needs no one to wait for it.
- **`verify`'s model checking.** The states of one connection are covered by the simulated
  scenarios and the random scripts, and the ledger's bound by a search of our own over a model
  (`scripts/ring-bound-search.py`), which can state the order of steps within a turn.
- **More FFI than one call.**
