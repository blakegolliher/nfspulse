# Architecture

This document has three parts: how the Rust reference is built and which of its choices bind
this implementation; how the Blood implementation is built today (phase A1); and what is
proposed for the phases after it. Proposals are marked as such. Each becomes a decision
record in [decisions/](decisions/) before it is built.

The reference is commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1). File names in
`src/*.rs` refer to it; names in `src/*.blood` refer to this directory.

## 1. The reference

### How it is built

- **Start-up** runs on the main thread, one endpoint after another, before the run's time
  zero: resolve the targets, find the client's identity, open each endpoint's RPC connection,
  and with `--export` fetch the root file handle through the port mapper and MOUNT. Nothing in
  start-up is timed. Time zero is 50 ms after start-up ends.
- **Probing** uses two threads for each endpoint. The RPC prober thread owns one non-blocking
  TCP connection and sends NULL (and GETATTR) calls on a timetable; the handshake thread opens
  and closes one new connection a second and times `connect()`. The threads own nothing but
  their sockets.
- **One unbounded channel** carries events (samples, connection changes, notes, `Finished`,
  `Interrupted`) from all threads to the main thread, which owns all state: the history, the
  statistics, and the display or the JSON writer. There are no locks and no shared data.
- **The prober loop** (`src/prober.rs`) repeats: reconnect if due, send the probes that are
  due, expire the probes past their deadline, stop if finished, wait for replies until the
  next thing is due, read. It never waits for a reply before sending the next call.
- **Output** is one of: a terminal UI (ratatui), a summary at the end of a counted run, or one
  JSON object a second.

Its dependencies are clap, ctrlc, hdrhistogram, ratatui (with crossterm), serde and
serde_json, rustix and socket2.

### Which of its choices bind this implementation

Every major choice of the reference falls into one of five classes:

- **Contract**: part of the behaviour a user or a script can observe. Kept exactly.
- **Protocol**: required by NFS, MOUNT, the port mapper, ONC RPC or XDR. Kept exactly.
- **Linux**: required or shaped by the operating system. Kept where the reason still holds.
- **Rust**: a consequence of the language or its libraries. Free to change.
- **History**: a choice that could have gone another way. Free to improve, with a decision
  record.

| Choice of the reference | Class | Here |
| --- | --- | --- |
| Command line: options, bounds, defaults, help text, error text, exit statuses | Contract | Kept; see [compatibility.md](compatibility.md) for three wording differences |
| A probe is due at `start + offset + n × interval`, whatever happened to earlier probes | Contract | Kept (`schedule.blood`) |
| Calls overlap when the server is slower than the interval | Contract | Kept (`prober.blood`, `flights.blood`) |
| Latency runs from just before the write to just after the read that completed the reply, on the monotonic clock | Contract | Kept (`prober.blood`) |
| Deadline is send time plus `--timeout`; a probe is lost when the clock reaches it; a reply read after it changes nothing | Contract | Kept |
| A reply read at exactly the deadline counts, if it is read before the deadline is looked at | Contract | Kept, and tested in both orders |
| A send more than 1 ms behind schedule is a late send; one further behind than the timeout is not sent and counts as lost and late | Contract | Kept |
| Every scheduled probe yields exactly one sample; a loss is never a latency | Contract | Kept |
| A reply with an unknown XID is ignored | Contract | Kept |
| Disconnect: every call in flight is lost at once; probes due while the link is down are lost, and not late unless the client is further behind than the timeout | Contract | Kept (the exception since phase A0) |
| Reconnecting after 250 ms, doubling to 5 s | Contract | Milestone 2 |
| Handshake probe: once a second, a new connection, `connect()` timed, capped at 900 ms | Contract | Milestone 2 |
| Layers as differences of medians, clamped at zero, never invented | Contract | Milestone 4 |
| Summary layout, JSON schema, completeness rule of a JSON second | Contract | Layout of the summary: milestone 1. The rest: milestone 4 |
| Percentiles of the summary from a histogram with 3 significant digits | Contract (the numbers), History (the means) | Milestone 4 decides. Today the summary is exact and says so |
| Terminal UI: panels, keys, colours | Contract | Milestone 5 |
| XDR, ONC RPC v2, record marking, AUTH_NONE and AUTH_SYS, NFSv3 NULL and GETATTR, MOUNT v3, port mapper v2 | Protocol | XDR, RPC, NULL: milestone 1. The rest: milestone 3 |
| Only NULL and GETATTR are ever sent to NFS; nothing is mounted | Contract and Protocol | Kept. This build sends NULL only |
| Record size limit of 64 KiB; fragments reassembled | Protocol (the marking), History (the limit) | Kept, limit included |
| Non-blocking socket and readiness waiting with a deadline | Linux | Kept, through `std.sys.Poll` (epoll with a nanosecond timeout) |
| `TCP_USER_TIMEOUT` on the RPC connection, so a dead peer is noticed | Linux | Milestone 2; needs `std.os.set_option` under the foreign-call service. See [decisions/0009](decisions/0009-tcp-user-timeout.md) |
| Reserved source port by `bind` before `connect` | Linux and Protocol | Milestone 3 |
| Identity read from `/proc/self/status` | Rust (avoids a crate feature) | Free; milestone 3 |
| Static musl binary | Contract of the release, Linux | Milestone 6; not yet possible to verify here, see [feasibility.md](feasibility.md) |
| One OS thread per prober and per handshake prober | Rust and History | Free. See section 3 |
| One unbounded channel of events to the main thread | Rust and History | Free, and the brief asks for no unbounded queue. See section 3 |
| The prober takes each sample out through the channel | Rust | Changed: the loop appends to a buffer the caller owns |
| Calls in flight kept in a queue (`VecDeque`) that is searched from the front | History | Changed: a ring indexed by XID. See [decisions/0007](decisions/0007-flight-ledger.md) |
| A new `Vec` for each encoded call and each assembled record | Rust idiom | Changed: one reused buffer each; records are lent as views. See [decisions/0003](decisions/0003-buffers-and-views.md) |
| Errors as enums with `Display`, converted with `From` and `?` | Rust idiom | Changed in form, same information: typed failure rows, converted where a layer ends. See [decisions/0004](decisions/0004-errors.md) |
| The reason of an error reply travels as text | History | Changed: a typed reason, turned into the same text at the edge |
| Tests of the prober run against a fake server on loopback with real time | Rust (no simulation at hand) | Changed: the same loop runs on a simulated clock and network. See [decisions/0005](decisions/0005-effects-and-simulation.md) |
| clap, ctrlc, hdrhistogram, ratatui, serde | Rust | Replaced by Blood's standard `cli`, `std.json`, and the `terminal` package where they suffice; each is decided in its milestone |

## 2. The Blood implementation today (phase A1)

### Shape

```
main ──► options.parse            command line ──► Options, or a usage text and a status
     └─► headless.run
           ├─ request_of          what this build can carry out, or a refusal naming a phase
           ├─ resolve             targets ──► one Endpoint (label, address) for each distinct address
           ├─ check_limits        what the run could need, against its budget (capacity)
           ├─ reactor             one poller, one thread, every endpoint
           │     └─ endpoint      the state machine of one endpoint, which never waits
           │           ├─ schedule      when each probe is due, and each endpoint's place in the interval
           │           ├─ flights       the calls in flight, by XID
           │           ├─ rpc           encode_call, Assembler, decode_reply
           │           │     └─ xdr
           │           └─ nfs3          the NULL procedure and the check of its result
           └─ summary.render      each endpoint's Counting ──► Tally ──► text
```

Each file is one namespace with a small public surface. Nothing lower in the diagram knows
about anything above it. `schedule`, `flights`, `xdr`, `rpc`, `nfs3`, `capacity` and `summary`
are pure: they read no clock and touch no socket, and take the time as a number where they
need it. `prober` holds the types of a sample and the rules for a late send, and a small
function that probes one connection through the reactor, which the tests of milestone 1
still use. `bench` is a second entry point for measurements and no part of the program.

### One endpoint

`endpoint.Endpoint` is everything that belongs to one endpoint and to no other: its
timetable, its connection, its record assembler, its ledger of calls in flight with their
deadlines, its XIDs, its back-off, and its counters. It never waits. Each of its steps
does a bounded amount of work and returns:

| Step | What it does | Bound |
| --- | --- | --- |
| `tend` | Starts an attempt to connect whose time has come, or gives up one that has taken longer than the timeout | one attempt |
| `send_due` | Takes the slots that are due and writes their calls | 4 writes and 256 slots (`SENDS_PER_TURN`, `SLOTS_PER_TURN`) |
| `expire` | Reports every call whose deadline has come as lost | the ledger; no system call |
| `ready` | The socket is ready: finishes an attempt to connect, or reads once | one read of 16 KiB (`READ_MAX`) |
| `digest` | Decodes the records of that read and reports their probes | what one read holds; no system call |
| `wake_ns` | Says when the endpoint next has something to do without its socket | none |

The connection is one of three states, and each change goes through one function:

```
        dial                     the socket becomes writable
Down ──────────► Connecting ──────────────────────────────► Up
 ▲  ▲                │  refused, or no answer within the timeout │
 │  └────────────────┘                                            │
 └───────────────────────────────────────────────────────────────┘
      closed by the server, an error, a record that is no reply,
      a write that fails or falls short
```

- **Connecting never blocks.** `std.sys.Net.connect_start` returns at once; the socket is
  registered for writing and the attempt is finished when the poller reports it, or given up
  after the probe timeout.
- **Trying again.** After a lost connection or a failed attempt the endpoint waits 250 ms,
  then twice as long each time up to five seconds, and a reply to a call in flight makes the
  wait short again. These are the reference's figures and rule.
- **Slots without a connection** are lost when they come due and are not late sends. Slots
  that came due during an attempt to connect are lost in the same way when the attempt ends,
  however it ends, as in the reference. A slot further behind than the timeout is lost and
  late, with or without a connection.
- **A batch has one clock reading.** The slots that `send_due` finds due belong to the clock
  reading it began with. If the batch is larger than a turn's budget, the next turn goes on
  with the same reading, so whether a slot is too late to send does not depend on how many
  turns its batch took, nor on a write that failed in the middle of it. Each request still
  has its own reading just before its write, which is where its latency begins.
- **XIDs outlive the connection.** The ledger hands them out, and it is the endpoint's, not
  the connection's. A reconnection goes on where the numbers were. A request that could not
  be written, or was written in part, has used up its XID: the server may have seen it.
- **A lost connection loses its calls at once**, each as one sample, and empties the
  assembler, so that nothing of one connection is ever read as part of the next.

### The reactor

`reactor.Reactor` owns the poller and the endpoints. One turn:

1. **Work.** For each endpoint in turn: `tend`, `send_due`, `expire`; retire it if every one
   of its slots has an outcome; ask when it next has something to do. The turn starts with a
   different endpoint each time.
2. **Wait** once, on all the sockets, until the earliest of those moments. If an endpoint
   has an unfinished batch the wait does not sleep.
3. **Read** from every socket the wait reported, one read each, and note the time right
   after each read.
4. **Decode** what was read and report each probe with its read's time.

Steps 3 and 4 are separate so that no endpoint's read waits for another endpoint's decoding:
a latency ends at its read. Nothing that was read is handled later than in the same turn, so
there is no queue of undecoded replies to bound.

What keeps endpoints independent:

- **No step blocks**, and each has the bound in the table above. An endpoint with more to do
  is served again in the next turn, after the others.
- **A failure belongs to its endpoint.** Every way to lose a connection is a `LinkLoss` that
  the endpoint's own step handles; nothing an endpoint does fails the reactor.
- **An event is matched to a connection, not to a descriptor.** A poller token carries the
  endpoint's position and a connection number that goes up whenever the endpoint closes a
  socket. An event for a socket that is gone, or for a number that a new socket has been
  given since, is dropped and counted.
- **The poller itself can fail.** Then no endpoint can be blamed and none can go on: every
  connection is given up with that reason, no new one is tried, and the turns go on by the
  clock alone so that every slot still gets its sample.
- **A finished endpoint gives its socket back at once**, and is passed over from then on.
  The others do not pay for it.

The wait of step 2 is what paces the loop. It always has a time limit, and a turn that has
endpoints with work ahead of them and no moment to wait for is a contract failure
(`a_moment_to_wait_for`): the program stops and says where, instead of turning without
waiting on a whole processor. No state of a correct reactor gets there; a wrong wake-up time
would.

What the reactor reports is a vector of events that the caller owns: a probe's sample, a
connection made, a connection lost, an attempt failed. The caller takes them in after every
turn and empties the vector; there is no queue between threads because there is one thread.

### The run

`headless.run` resolves the targets, checks the run's limits, connects every endpoint at the
same time before the run starts, fixes the start 50 ms ahead, gives each endpoint its place
in the interval (`schedule.stagger`: the first half of the interval is shared out among the
endpoints, as in the reference), and turns the reactor until it is finished. After each turn
it counts the samples under their endpoints and prints a sentence for what happened to a
connection, in the reference's words and, like the reference, never the same sentence twice
in a row for one endpoint. At the end it prints a table for each endpoint.

### Ownership and buffers

- A connection is a linear value (`std.os.Fd`), so an endpoint is linear and so is the
  reactor's vector of endpoints: the compiler checks that every socket is closed exactly
  once on every path. The link changes in one function, because the compiler refuses an
  assignment that would discard a socket ([blood-idioms.md](blood-idioms.md)).
- Each endpoint has one `Bytes` buffer for its outgoing call and one `Assembler` for what it
  receives, which lends each finished record as a view that is valid until the next call.
- Between the two clock readings of a probe nothing is allocated: encoding writes into the
  reused buffer, and the ledger is a ring that grows only when more calls are in flight
  than it has seats, and goes back to its first size when it is empty.
- How large a ledger can get is a function of the settings, and a run that could need more
  than its budget is refused before it starts
  ([decisions/0014](decisions/0014-resource-policy.md), [capacity.md](capacity.md)).
- A run keeps four counts for each endpoint and the latency of each answered probe, and
  limits itself to 8,000,000 probes until the histograms of phase B2.

### Effects

Neither the endpoint nor the reactor calls the operating system. They ask for three
services, named in their signatures: `needs { std.sys.Clock, std.sys.Net, std.sys.Poll }`.
The program provides the machine's. The tests provide `std.sim`'s clock and network, where
time moves only when the test says so, and wrap a service in a small layer to make the
client itself misbehave: a wait that comes back late, a write that fails, a clock that
jumps between two readings, a poller that reports events for sockets that are gone.

So the reactor that ships is the reactor that is tested, with many endpoints, at exact
nanoseconds. See [decisions/0005](decisions/0005-effects-and-simulation.md) for what this
proves and what it cannot.

`headless.run` asks in the same way for name resolution, the process identifier and standard
output, and its tests provide a name table, simulated servers and capture the output.

### Errors

Each layer has its own failure type and says in its signature what it can fail with
(`fails { Malformed }`). A layer converts the failures of the layer below at the point where
it calls down, so no failure travels upward untyped. Every way to lose a connection is one
variant of `LinkLoss`; the endpoint's step that meets it turns it into lost samples, an event
with the reason, and a time to try again. See [decisions/0004](decisions/0004-errors.md).

The texts are the reference's, compared by the generated vectors
(`src/reference_vectors_tests.blood`) and by `scripts/compare-cli.py`.

### The Blood techniques this rests on

- **Linear values for sockets**, through structures and vectors: a connection cannot leak
  or be closed twice, and replacing one is forced through the function that also takes it
  off the poller.
- **Services and layers**: the clock, the network and the poller are named in signatures and
  substituted whole in tests, which is what lets a hundred endpoints run at exact simulated
  nanoseconds, and a stall be put between any two lines.
- **Typed failure rows**: `fails { LinkLoss }` inside an endpoint, converted where the layer
  ends; the compiler lists what is not handled.
- **Contracts**: `requires` on what must hold (an endpoint's index is its position, a token's
  index fits its half), which trap with a backtrace instead of going on wrongly.
- **Explicit state machines as enums**, matched exhaustively: adding a state is a compile
  error at every place that must decide about it.
- **Borrowed views** into reused buffers, checked by escape analysis, so decoding copies
  nothing.
- **The deterministic tape** of `std.sim` for property tests, with shrinking.

No task, thread, channel, lock or foreign call is used.

### How it is tested

| Layer | What | Where |
| --- | --- | --- |
| Protocol | Fixtures written out from the RFCs; every truncation; every discriminant; properties over random inputs | `xdr_tests`, `rpc_tests`, `nfs3_tests` |
| Protocol, against the reference | 439 inputs, many damaged, through the reference's own encoder, decoder and assembler | `reference_vectors_tests` (generated by `harness/src/bin/refvectors.rs`) |
| Timetable and ledger | Calculated expectations; the reference's figures for the stagger; a model-based property test of the ledger against a searched list | `schedule_tests`, `flights_tests` |
| One connection | The scenarios of milestone 1 on the simulated clock and network, with exact expected latencies, and 300 random scripts checked against an independent calculation, all through the reactor; the worst cases of the ledger | `prober_tests` |
| Many endpoints | Every scenario the brief of phase A1 names, each with exact simulated times, one outcome for every slot, and the healthy neighbour's samples compared with a run without the faulty one | `reactor_tests` |
| Capacity | The limit's figures, the seat's size, what a ledger allocates, and what the budget lets through | `capacity_tests`; `scripts/ring-bound-search.py` |
| Liveness | A watchdog stops a test whose loop waits without time passing, or whose reactor turns without doing anything | `watch_tests` ([decisions/0013](decisions/0013-liveness-watchdog.md)) |
| Command line | The reference's help page and error texts as fixtures | `options_tests` |
| Counted run | Refusals; targets to endpoints; the limits; the sentences; whole runs against several simulated servers with captured output | `headless_tests` |
| Whole program, against the reference | Text of the command lines; server behaviours on loopback, with stated tolerances; many servers on loopback with a check of every slot | `scripts/compare-cli.py`, `scripts/compare-probe.py`, `scripts/measure-reactor.py` |
| The tests themselves | Planted defects, each of which a test must catch by failing | `scripts/mutation-check.py` |
| The comparison's timing checks | 13 made-up series of arrival times with known defects, each of which must be judged as it should be | `scripts/compare-probe.py --self-test` |

## 3. Proposed for the phases ahead

None of this is built. Each item is a question that its phase answers with a decision record
and an experiment. The phases are in [milestones.md](milestones.md).

### Phase A2: the complete probe engine

**The handshake probe.** A TCP connection made and closed once a second for each endpoint,
timed from the start of the attempt to the socket becoming writable. The reactor already
connects without blocking, so a handshake is one more socket under an endpoint's token, with
its own timetable, placed in the middle of the endpoint's part of the interval as the
reference places it.

**`TCP_USER_TIMEOUT`** needs the foreign-call service; see
[decisions/0009](decisions/0009-tcp-user-timeout.md).

**Output that cannot hold up the reactor (proposed).** The run prints its sentences between
two turns, with a write that can block if nobody reads standard error. The reference prints
from its main thread, where a blocked write delays no probe. With JSON lines (phase B3) this
matters for standard output too. The proposal is a bounded buffer that is written when the
descriptor is ready, under the same poller, with a visible count of what had to wait; the
alternative is a writer task fed through a bounded channel.

**Interrupts.** A summary on Ctrl-C and SIGTERM needs a signal to reach the reactor:
`std.sys.Signals` gives a descriptor that the poller can watch
(`experiments/signals.blood`).

**What the review of phase A0 left for this phase** is in [milestones.md](milestones.md):
XIDs across reconnection with duplicate and stale replies, and the ledger under
reconnection.

### Phase B1: the metadata path

The port mapper, MOUNT and GETATTR are more of what `xdr.blood` and `rpc.blood` already do.
The set-up client is blocking and untimed in the reference, and can be here. AUTH_SYS is
already encoded and compared with the reference. A reserved source port needs `bind` before
`connect`; whether `std.sys.Net` offers that is not yet checked.

### Phases B2 and B3: statistics and output

`std.json`'s derive writes the reference's line byte for byte, including the key that is
absent without an export and `null` with one (shown in `experiments/json_tests.blood`). The
histogram is the open question: there is no HDR histogram in Blood's packages, so either its
bucket rule is implemented here (it is small, and the reference's own output is the oracle),
or the summary's percentiles change in the last digits, which needs the owner's approval.

A summary on Ctrl-C and SIGTERM needs a signal to reach the reactor, which the signal
descriptor of `std.sys.Signals` makes possible ([feasibility.md](feasibility.md)); phase A2
registers it.

### Phase C: the terminal UI

The `terminal` package gives a cell grid with a diffing encoder, decoded keys, and a wait
with a deadline. `tui`'s widget tree cannot paint a free canvas, so a chart-heavy display
owns its loop and draws into the grid, as the upstream process monitor does. The experiment
in `experiments/term` shows the package resolves offline at the pinned version and that the
glyphs of the reference's display each take one cell.
