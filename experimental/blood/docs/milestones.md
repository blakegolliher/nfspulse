# Milestones

The plan of the experiment, and the record of each milestone. Work stops at the end of every
milestone for an independent review; the next one begins when the project owner says so.

| Milestone | What | State |
| --- | --- | --- |
| M0 | Research and feasibility | Done, waits for review |
| M1 | Protocol and single-endpoint spike | Done, waits for review |
| M2 | Timing and probe engine | Not started |
| M3 | Full NFS metadata support | Not started |
| M4 | Statistics and headless compatibility | Not started |
| M5 | Native Blood terminal UI | Not started |
| M6 | Performance and deployment | Not started |
| M7 | Publication readiness | Not started; needs approval |

## M0: research and feasibility

What had to be established, and where the evidence is.

| Required | State | Evidence |
| --- | --- | --- |
| Pinned Blood toolchain | Done | 0.0.28; [decisions/0001](decisions/0001-toolchain.md) |
| Pinned Rust reference commit | Done | `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1); `README.md` |
| Working Blood build and test environment | Done | `scripts/build.sh`, `scripts/test.sh`; [validation-m1.md](validation-m1.md) |
| Native package inventory | Done | [feasibility.md](feasibility.md), section 2 |
| Feature compatibility matrix | Done | [compatibility.md](compatibility.md) |
| Proposed architecture | Done | [architecture.md](architecture.md), section 3; [decisions/0008](decisions/0008-concurrency-model.md) |
| Risk register | Done | [risk-register.md](risk-register.md) |
| Linux platform compatibility assessment | Done | [feasibility.md](feasibility.md), section 3 |

Experiments, each a disposable program or test under `experiments/`:

| To verify | Result | Where |
| --- | --- | --- |
| TCP connection establishment | Works | `tcp.blood` |
| Raw byte transmission and reception | Works | `tcp.blood` |
| Monotonic nanosecond timing | Works | `timing.blood` |
| Deadline-based waiting | Works, with a nanosecond timeout on Linux 5.11 and later | `timing.blood` |
| Concurrent outstanding operations | Works | `tcp.blood` |
| Task cancellation | Works | `tasks_tests.blood` |
| Native effect substitution | Works | `sim_tests.blood` |
| Terminal package availability | Available, resolves offline at the pinned version | `term/` |
| Native JSON capability | Works; the reference's line is reproduced byte for byte | `json_tests.blood` |
| Native CLI capability | Works; 33 of 36 command lines byte-identical | the product's `options.blood` |
| Signals reaching application code (added) | Works | `signals.blood` |
| Binding a source port before connecting (added) | Works | `bind.blood` |
| Static linking (added) | **Not verified**: no musl sysroot on the development machine | [feasibility.md](feasibility.md) |

Blockers found: none for milestones 1 to 5. For milestone 6, static linking and old kernels
are open (risks R4 and R5).

## M1: protocol and single-endpoint spike

| Required | State | Where |
| --- | --- | --- |
| XDR primitives | Done | `src/xdr.blood` |
| ONC RPC call encoding | Done, AUTH_NONE and AUTH_SYS | `src/rpc.blood` |
| RPC record assembly | Done | `src/rpc.blood` (`Assembler`) |
| RPC reply decoding | Done | `src/rpc.blood` (`decode_reply`) |
| NFSv3 NULL procedure | Done | `src/nfs3.blood` |
| TCP connection to a single endpoint | Done | `src/headless.blood` |
| A measured NULL probe | Done | `src/prober.blood` |
| Deterministic protocol tests | Done | `*_tests.blood`; 160 tests |
| A comparison against the Rust reference | Done | `scripts/compare-cli.py`, `scripts/compare-probe.py`, `src/reference_vectors_tests.blood` |

Beyond what was required, because the spike needed it to be comparable with the reference:
the absolute timetable, overlapping calls, deadlines and late sends (the heart of M2, for one
connection); the whole command line; the summary's layout.

Deliberately not done, as the assignment says: more than one endpoint, the handshake probe,
reconnecting, statistics beyond one row of a summary, JSON, and the terminal UI.

**The question of this milestone:** can Blood express a correct, testable, idiomatic and
sufficiently precise foundation for nfspulse? The implementer's answer is yes, with the
evidence in [validation-m1.md](validation-m1.md) and the limits in
[risk-register.md](risk-register.md). The answer that counts is the reviewer's.

## M2: timing and probe engine

Scope from the brief: absolute scheduling, tracking of outstanding transactions, independent
handshake probes, multiple endpoints, timeout and late-send behaviour, reconnection,
cancellation, fault-injection tests, deterministic scheduler tests.

What milestone 1 leaves for it:

- Decide the concurrency model with a measurement ([decisions/0008](decisions/0008-concurrency-model.md)).
- Decide `TCP_USER_TIMEOUT` ([decisions/0009](decisions/0009-tcp-user-timeout.md)).
- Reconnecting with the reference's back-off (250 ms, doubling to 5 s), and its notes.
- The handshake probe: a non-blocking connect once a second, capped at 900 ms.
- Staggered offsets for several endpoints; resolving a name to all its addresses.
- A scripted server inside the simulation that reacts to what it receives.
- Use of the simulation's fault injection (resets, short reads, partitions).
- Signals: stop on Ctrl-C and SIGTERM through the poller.
- Samples delivered as they happen instead of collected to the end.
- A comparison under CPU pressure, and against a real NFS server if the owner permits.

## M3: full NFS metadata support

Scope from the brief: port mapper, MOUNT, AUTH_SYS, GETATTR, root handle management, reserved
ports, export failure and recovery.

Known from milestone 0 and 1: AUTH_SYS is already encoded and compared with the reference;
binding before connecting works; the set-up client can be blocking, as in the reference.

## M4: statistics and headless compatibility

Scope from the brief: history, histograms, percentiles, layers, slowness, the headless
summary, JSON Lines, the complete command line.

Open: the histogram (risk R7). Known: the JSON derive reproduces the line.

## M5: native Blood terminal UI

Scope: the display of the reference, on Blood's terminal packages. Known: a drawing loop of
our own over the `terminal` package's grid (risk R8).

## M6: performance and deployment

Scope: measured comparison with the reference; packaging. The reference's release is a
static musl binary; that is not yet shown to be possible here (risk R5), and kernels before
5.11 need attention (risk R4). No performance claim is made before this milestone has
reproducible evidence.

## M7: publication readiness

Nothing is published, released or submitted to Bloodfolio without the project owner's
approval.
