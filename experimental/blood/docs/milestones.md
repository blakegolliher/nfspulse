# Milestones and phases

The plan of the experiment, and the record of each step. Work stops at the end of every step
for an independent review; the next one begins when the project owner says so.

The first brief planned eight milestones, M0 to M7, and M0 and M1 were done under it. The
second brief, "Road to Beta", plans the rest as four phases towards a beta, 0.1.0-beta.1.
The phases cover what M2 to M7 covered.

| Step | What | State |
| --- | --- | --- |
| M0 | Research and feasibility | Done. Not yet approved by the independent review |
| M1 | Protocol and single-endpoint spike | Done. Not yet approved by the independent review |
| A0 | Readiness of M1 for review: the open correctness questions | Done, waits for review |
| A1 | Multi-endpoint reactor feasibility | Not started; begins after the review of A0 |
| A2 | The complete probe engine | Not started |
| B1 | NFS metadata: portmapper, MOUNT, AUTH_SYS, GETATTR, reserved ports | Not started |
| B2 | Statistics and aggregation in bounded memory | Not started |
| B3 | JSON Lines and summaries | Not started |
| C | The terminal UI, with Blood's own terminal packages | Not started |
| D1 | Correctness qualification | Not started |
| D2 | Performance qualification, on an idle machine | Not started |
| D3 | Validation against real NFS servers | Not started; needs the owner's endpoints and authorization |
| D4 | Linux compatibility and packaging | Not started |
| D5 | Demonstration and publication materials | Not started; nothing is published without approval |

The owner's decisions that shape the phases are in
[decisions/0012](decisions/0012-owner-decisions-for-beta.md).

Older documents, and the sentences with which the program refuses a feature it does not have
yet, still name the milestones of the first plan ("comes with milestone 2"). They are left
as they are: each sentence goes when its feature arrives. Milestone 2 is phases A1 and A2,
milestone 3 is B1, milestone 4 is B2 and B3, milestone 5 is C, milestones 6 and 7 are D.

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
| Deterministic protocol tests | Done | `*_tests.blood`; 160 tests (186 since phase A0) |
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

## A0: readiness of M1 for independent review

The assignment: investigate the open review questions about the M1 code (the order of a
reply and its deadline, shared receive timestamps, XID wrap-around, the ledger's capacity
and collisions, partial writes, fragmented records, the changed comparison checks, the
mutation test that hung), add focused tests for what was unresolved, replace the reliance on
a time limit by a liveness test, and weaken nothing.

| Question | Result | Where |
| --- | --- | --- |
| Reply and deadline ordering | Same rule as the reference, both outcomes of a tie now tested; no defect | [validation-a0.md](validation-a0.md) |
| Shared receive timestamps | One reading serves every reply of a read, and it is taken after the read; now tested, it was not before | same |
| XID wrap-around | No defect; three more cases tested | same |
| Ledger capacity and collisions | No collision possible. **The documented bound was wrong** (one timeout's worth; it is three, and four if the client is held up in the middle of a turn) and is corrected and tested | same; [decisions/0007](decisions/0007-flight-ledger.md) |
| Partial writes | Handled as the reference handles them; **untested before**, now tested, and observed on a real socket | same; `experiments/sendfull.blood` |
| Fragmented RPC records | No defect; bounded buffering now tested | same |
| The changed comparison checks | **The change had lost sensitivity** to a timetable that slips once. Restored, with strict checks and a self-test | same; [decisions/0010](decisions/0010-differential-testing.md) |
| The hanging mutation | A watchdog fails the test within seconds; a hung run now fails the mutation check | same; [decisions/0013](decisions/0013-liveness-watchdog.md) |
| Found on the way | **A defect in accounting**: probes lost without a connection were never late sends, where the reference counts those the client was too far behind to send. Fixed, test first | same |

## What milestone 1 leaves for phase A

From the scope of the old M2, now A1 and A2:

- Decide the concurrency model with a measurement ([decisions/0008](decisions/0008-concurrency-model.md)).
- Set `TCP_USER_TIMEOUT` ([decisions/0009](decisions/0009-tcp-user-timeout.md)).
- Reconnecting with the reference's back-off (250 ms, doubling to 5 s), and its notes. After
  an attempt to reconnect, the reference reports the slots that came due meanwhile as lost
  and not late, whatever their age; the rule for late sends without a connection (above)
  applies between attempts.
- XIDs that continue across the connections of one endpoint, as the reference's do. A new
  ledger must start at the old one's next XID.
- The handshake probe: a non-blocking connect once a second, capped at 900 ms.
- Staggered offsets for several endpoints; resolving a name to all its addresses; IPv6.
- A scripted server inside the simulation that reacts to what it receives.
- Use of the simulation's random fault injection (resets, short reads, partitions).
- Signals: stop on Ctrl-C and SIGTERM through the poller.
- Samples delivered as they happen instead of collected to the end.
- A run without end, with every part of its state bounded.
