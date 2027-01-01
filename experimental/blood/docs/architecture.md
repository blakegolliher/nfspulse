# Architecture

This document has three parts: how the Rust reference is built and which of its choices bind
this implementation; how the Blood implementation is built today (milestone 1); and what is
proposed for the milestones after it. Proposals are marked as such. Each becomes a decision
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

## 2. The Blood implementation today (milestone 1)

### Shape

```
main ──► options.parse            command line ──► Options, or a usage text and a status
     └─► headless.run
           ├─ request_of          what this build can carry out, or a refusal naming a milestone
           ├─ resolve             one target ──► one Endpoint (label, address)
           ├─ std.sys.Net.connect
           ├─ prober.probe        the loop of one connection ──► Vec<Sample>
           │     ├─ schedule      when each probe is due
           │     ├─ flights       the calls in flight, by XID
           │     ├─ rpc           encode_call, Assembler, decode_reply
           │     │     └─ xdr
           │     └─ nfs3          the NULL procedure and the check of its result
           └─ summary.render      Vec<Sample> ──► Tally ──► text
```

Each file is one namespace with a small public surface. Nothing lower in the diagram knows
about anything above it. `schedule`, `flights`, `xdr`, `rpc`, `nfs3` and `summary` are pure:
they read no clock and touch no socket, and take the time as a number where they need it.

### The probe loop

`prober.probe` owns the connection for its whole life and returns when every slot of the
timetable has a sample. One turn of its loop:

1. **Send what is due.** For each slot whose time has come: if it is further behind than the
   timeout, it is not sent and becomes a sample `Lost` with `sent_late`. Otherwise the call is
   encoded into the one request buffer, the clock is read (`sent_ns`), and the buffer is
   written with one `send`. The flight (slot, scheduled time, send time, deadline) goes into
   the ledger under its XID. A short write means the kernel's send buffer is full: the
   connection is given up, since half a call on the wire cannot be taken back.
2. **Expire what is overdue.** Every flight whose deadline the clock has reached becomes a
   sample `Lost`.
3. **Finished?** When the timetable is exhausted and no flight is open, return.
4. **Wait** for the socket to become readable, at most until the next slot is due or the next
   deadline passes, whichever is first. The wait takes a nanosecond timeout.
5. **Read.** One `recv` of up to 16 KiB into the assembler. The clock is read right after it
   (`received_ns`), before any decoding. Each complete record is decoded; the flight with its
   XID is taken from the ledger and becomes a sample: `Answered` with
   `received_ns - sent_ns`, or `ErrorReply` with a typed reason, or, if `received_ns` is past
   the deadline, `Lost`.

When the connection is lost (the server closed it, an I/O error, a record over the limit, a
reply that is not RPC), every flight is lost at once and every remaining slot is lost at the
time it was due. Milestone 2 replaces that last part with reconnecting.

The order of steps 1 and 2 and the tie rules are the reference's. They are stated in
[decisions/0006](decisions/0006-timing-and-waiting.md) and each has a test.

### Ownership and buffers

- The connection is a linear value (`std.os.Fd`): the compiler checks that every path closes
  it exactly once. `probe` takes it by `move`.
- One `Bytes` buffer holds the outgoing call and is reused for every probe. One `Assembler`
  holds received bytes and the record being assembled, and lends each finished record as a
  view (`[u8]`) that is valid until the next call. A decoded reply holds a view of the
  results inside that record. The compiler's escape analysis checks these borrows.
- After start-up, a probe allocates nothing between its two clock readings: encoding writes
  into the reused buffer, and the ledger is a ring that grows only when more calls are in
  flight than ever before.
- Samples go into a `Vec` that the caller owns and sizes. Milestone 1 keeps every sample of a
  run until the summary, and so limits `--count` to 1,000,000; milestone 4 replaces the
  vector with histograms and a bounded window.

### Effects

The loop does not call the operating system. It asks for three services, named in its
signature: `needs { std.sys.Clock, std.sys.Net, std.sys.Poll }`. The program provides the
machine's. The tests provide `std.sim`'s clock and network, where time moves only when the
test says so, and wrap the poller in a small layer to make the client itself stall.

So the loop that ships is the loop that is tested, at exact nanoseconds: a reply that arrives
one nanosecond after its deadline, a client that wakes 30 ms late, two replies in one read, a
reply cut into single bytes, an XID that wraps. See
[decisions/0005](decisions/0005-effects-and-simulation.md) for what this proves and what it
cannot.

`headless.run` asks in the same way for name resolution, the process identifier and standard
output, and its tests provide a name table and capture the output.

### Errors

Each layer has its own failure type and says in its signature what it can fail with
(`fails { Malformed }`). A layer converts the failures of the layer below at the point where
it calls down, so no failure travels upward untyped. Inside the probe loop every way to lose
the connection is one variant of `LinkLoss`; the loop fails with it from wherever it happens,
and one handler at the top of the connection's life turns it into lost samples and a
sentence. See [decisions/0004](decisions/0004-errors.md).

The texts are the reference's, compared by the generated vectors
(`src/reference_vectors_tests.blood`) and by `scripts/compare-cli.py`.

### How it is tested

| Layer | What | Where |
| --- | --- | --- |
| Protocol | Fixtures written out from the RFCs; every truncation; every discriminant; properties over random inputs | `xdr_tests`, `rpc_tests`, `nfs3_tests` |
| Protocol, against the reference | 439 inputs, many damaged, through the reference's own encoder, decoder and assembler | `reference_vectors_tests` (generated by `harness/src/bin/refvectors.rs`) |
| Timetable and ledger | Calculated expectations; a model-based property test of the ledger against a searched list | `schedule_tests`, `flights_tests` |
| Probe loop | 40 scenarios on the simulated clock and network, with exact expected latencies, and 300 random scripts checked against an independent calculation. Test layers make the simulated host slow, stalled, or unwilling to take a write | `prober_tests` |
| Liveness | A watchdog in the simulated world stops a test whose loop waits without time passing | `watch_tests` ([decisions/0013](decisions/0013-liveness-watchdog.md)) |
| Command line | The reference's help page and error texts as fixtures | `options_tests` |
| Counted run | Refusals; resolution through a name table; two whole runs on the simulated network with captured output | `headless_tests` |
| Whole program, against the reference | Text of 36 command lines; ten server behaviours on loopback, with stated tolerances | `scripts/compare-cli.py`, `scripts/compare-probe.py` |
| The tests themselves | 106 planted defects, each of which a test must catch by failing | `scripts/mutation-check.py` |
| The comparison's timing checks | 13 made-up series of arrival times with known defects, each of which must be judged as it should be | `scripts/compare-probe.py --self-test` |

## 3. Proposed for the milestones ahead

None of this is built. Each item is a question that its milestone answers with a decision
record and an experiment. The headings name the milestones of the first plan; the phases that
took their place are in [milestones.md](milestones.md) (milestone 2 is phases A1 and A2,
milestone 3 is B1, milestone 4 is B2 and B3, milestone 5 is C, milestones 6 and 7 are D).

### Milestone 2: many endpoints, handshakes, reconnecting

**One reactor instead of two threads for each endpoint (proposed).** The reference needs a
thread for each prober because a thread is how Rust's standard library waits on one socket
with a deadline, and a second for each handshake because `connect_timeout` blocks. With
`std.sys.Poll`, one wait can cover every RPC socket and every handshake socket (a
non-blocking `connect` is ready when the socket becomes writable), with one deadline: the
earliest slot or deadline of any endpoint. What must hold, and must be shown by tests before
this is adopted:

- **Independence.** An endpoint that is slow, silent or dead must not delay another
  endpoint's sends. In a reactor this holds if no step blocks and each turn costs little; the
  test is a run where one simulated endpoint stalls while another's send lateness is measured.
- **Failure isolation.** A failure on one connection ends as that endpoint's `LinkLoss`,
  never as the reactor's.
- **Scheduling accuracy.** One thread must send every due probe within the late-send
  threshold at the largest supported load: 1 ms intervals and on the order of a hundred
  endpoints. This is a measurement, to be made against the reference on the same machine. If
  one thread cannot hold it, the fallback is a fixed, small number of reactors, each with its
  share of the endpoints, under Blood's structured tasks. The feasibility experiments show
  that tasks with cancellation work ([feasibility.md](feasibility.md)).

**Events without an unbounded queue (proposed).** The reference sends every sample through an
unbounded channel. With one reactor there is no second thread to send to: the reactor can
hand each turn's samples to the owner of the state directly, as a borrowed slice or through a
service the caller provides (which is also how a test would collect them). If milestone 2
ends with several reactors, the channel between them and the state must be bounded, and what
happens when it is full must be decided so that no sample is dropped.

**Reconnecting, `TCP_USER_TIMEOUT`, and the handshake probe** follow the reference's rules.
The socket option needs the foreign-call service; see
[decisions/0009](decisions/0009-tcp-user-timeout.md).

**A scripted server for the simulated network.** The tests of milestone 1 put replies on the
wire ahead of time with their delays. Reconnecting needs a server that reacts: accepts again,
answers what it receives. `std.sim` has `listen` and `accept`; the open question is whether a
scripted server runs as a task inside the simulation or as a layer around the poller.

### Milestone 3: the metadata path

The port mapper, MOUNT and GETATTR are more of what `xdr.blood` and `rpc.blood` already do.
The set-up client is blocking and untimed in the reference, and can be here. AUTH_SYS is
already encoded and compared with the reference. A reserved source port needs `bind` before
`connect`; whether `std.sys.Net` offers that is not yet checked.

### Milestone 4: statistics and output

`std.json`'s derive writes the reference's line byte for byte, including the key that is
absent without an export and `null` with one (shown in `experiments/json_tests.blood`). The
histogram is the open question: there is no HDR histogram in Blood's packages, so either its
bucket rule is implemented here (it is small, and the reference's own output is the oracle),
or the summary's percentiles change in the last digits, which needs the owner's approval.

A summary on Ctrl-C and SIGTERM needs a signal to reach application code. That is not yet
shown to be possible; see the risk register.

### Milestone 5: the terminal UI

The `terminal` package gives a cell grid with a diffing encoder, decoded keys, and a wait
with a deadline. `tui`'s widget tree cannot paint a free canvas, so a chart-heavy display
owns its loop and draws into the grid, as the upstream process monitor does. The experiment
in `experiments/term` shows the package resolves offline at the pinned version and that the
glyphs of the reference's display each take one cell.
