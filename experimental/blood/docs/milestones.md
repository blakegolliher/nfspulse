# Milestones and phases

The plan of the experiment, and the record of each step. Every step is committed and pushed for an
independent review. Up to phase A2.1 work then stopped until the project owner said so. The owner
decided on 2027-01-01 that the later phases follow one another without waiting.

The first brief planned eight milestones, M0 to M7, and M0 and M1 were done under it. The
second brief, "Road to Beta", plans the rest as four phases towards a beta, 0.1.0-beta.1.
The phases cover what M2 to M7 covered.

| Step | What | State |
| --- | --- | --- |
| M0 | Research and feasibility | Done. Not yet approved by the independent review |
| M1 | Protocol and single-endpoint spike | Done. Not yet approved by the independent review |
| A0 | Readiness of M1 for review: the open correctness questions | Done. Accepted by the independent review for progression to A1, with four follow-ups |
| A1 | A working multi-endpoint reactor | Done. Conditionally accepted by the independent review for progression to A2 |
| A2 | The complete probe engine | Done. The architecture is accepted by the independent review; its corrections (A2.1) are in and wait for review. The performance qualification and the Ubuntu kernels are pending: see [validation-a2.md](validation-a2.md) |
| B1 | NFS metadata: portmapper, MOUNT, AUTH_SYS, GETATTR, reserved ports | Done on loopback and on the simulated host, see [validation-b1.md](validation-b1.md). A server in the owner's lab has been probed as well, for some seconds at a time |
| B2 | Statistics and aggregation in bounded memory | Done, with B3: see [validation-b3.md](validation-b3.md) |
| B3 | JSON Lines and summaries | Done, see [validation-b3.md](validation-b3.md) |
| C | The terminal UI, with Blood's own terminal packages | Not started |
| D1 | Correctness qualification | Not started |
| D2 | Performance qualification, on an idle machine | Not started |
| D3 | Validation against real NFS servers | Begun: short runs against one server in the owner's lab, with phase B1 ([validation-b1.md](validation-b1.md), section 3). Long runs and other servers are still to come |
| D4 | Linux compatibility and packaging | Not started |
| D5 | Demonstration and publication materials | Not started; nothing is published without approval |

The owner's decisions that shape the phases are in
[decisions/0012](decisions/0012-owner-decisions-for-beta.md).

The records of milestones 0 and 1 and of phase A0 still name the milestones of the first
plan. Milestone 2 is phases A1 and A2, milestone 3 is B1, milestone 4 is B2 and B3,
milestone 5 is C, milestones 6 and 7 are D. Since phase A1 the program names the phase when
it refuses a feature it does not have yet.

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
| Deterministic protocol tests | Done | `*_tests.blood`; 160 tests (186 since phase A0, 259 since phase A1, 372 since phase A2, 398 since phase A2.1) |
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

## A1: a working multi-endpoint reactor

The assignment: a working NULL probe of several endpoints, with an architecture that is
shown to keep endpoints independent and to be fair, a resource model that can be defended,
measurements against the reference on loopback, and the four follow-ups of the review of
phase A0. Not another plan.

What was built: `endpoint.blood` (the state machine of one endpoint), `reactor.blood` (one
poller and one thread for all of them), `capacity.blood` (what a run can need), and a
command line that takes several targets. [architecture.md](architecture.md) describes
them; [decisions/0008](decisions/0008-concurrency-model.md) has the decision and its
evidence; [validation-a1.md](validation-a1.md) has the commands and what they printed.

The scenarios the brief names, each a test in `reactor_tests.blood` on the simulated host,
with exact times and one outcome for every slot:

| Scenario | Test |
| --- | --- |
| 1. Two healthy endpoints with independent schedules | "two healthy endpoints keep their own timetables and get their own latencies" |
| 2. A healthy endpoint and a stalled one | "a server that answers nothing loses its own probes and leaves its neighbour's samples as they were"; "a server that has stopped reading loses its connection at each call, and no XID is used twice" |
| 3. A healthy endpoint and an unreachable one | "an address where nothing listens loses its probes, is tried again ever more slowly, and leaves its neighbour alone"; "an address that does not answer a connection attempt is given up after the timeout, and its neighbour is not held up" |
| 4. A healthy endpoint beside a server that keeps disconnecting | "a server that keeps hanging up is reconnected each time, and its neighbour's samples stay as they were" |
| 5. Several endpoints with replies out of order | "replies out of order on several endpoints are each matched to their own call" |
| 6. Deadlines at the same moment on several endpoints | "four endpoints whose deadlines fall at the same moments each lose their own probes, and a fifth is answered"; "replies that reach three endpoints at their deadlines exactly all count" |
| 7. Several fragmented streams | "replies that arrive in pieces on several connections each end at the read that completes them" |
| 8. Malformed records stay with their endpoint | "a record that is no reply ends its own connection only" |
| 9. Long stalls and recovery | "after a stall of half a second every endpoint accounts for each slot and goes on as before"; "a hundred thousand overdue slots are each reported once, a few hundred to a turn" |
| 10. Cleanup and stale poller events | "events for a connection that is gone, or for no endpoint at all, are dropped and change nothing"; "an event under the token of the connection before does not touch the connection that replaced it" |
| 11. Sustained operation without accumulating state | "thirty seconds of probing three servers leave no more behind than the first second" |

Fairness, each with a test there: one endpoint with a thousand replies at once; the bound
on one endpoint's work in a turn (four writes, 256 slots); a backlog on every endpoint
after a stall, worked off four calls to an endpoint a turn with no reply waiting for
another endpoint's backlog; connections before the run opened together.

The follow-ups of the review of phase A0:

| Follow-up | Result | Where |
| --- | --- | --- |
| 1. Accounting after a failed write | **The difference from the reference was real and is removed.** A batch of due slots has one clock reading, kept when a write fails in the middle and when the batch takes several turns. Two tests, each of which fails when the engine takes a fresh reading for each slot. Slots lost during an attempt to reconnect are lost and not late, as in the reference | `prober_tests`: "after a write fails in the middle of a batch...", "a batch that takes several turns..." (since phase A2: "no request is written further behind its slot than the timeout..."); `reactor_tests`: "a connection that takes 30 ms to open..." |
| 2. The ledger's capacity | Established anew for the reactor by an exhaustive search and a test that drives the worst case: `3q + 3 + 4` calls for one timetable, `6q + 6 + 4` for two. A capacity model for 1 to 256 endpoints with measured allocation and resident memory. An explicit budget of 1 GiB, checked before a run starts, that refuses and never truncates | [decisions/0014](decisions/0014-resource-policy.md); [capacity.md](capacity.md); `capacity_tests`; `scripts/ring-bound-search.py` |
| 3. The life of an XID | XIDs go on across reconnection, and the XID of a request that could not be written is not used again. Tested together with a wrap. The rest is for phase A2 (below) | `reactor_tests`: "the XIDs go on across a reconnect that falls on their wrap", "a server that has stopped reading..." |
| 4. Deadlines and receive times | The rules of milestone 1 are kept, and every test of them now runs through the reactor: the send time just before the write, the receive time just after the read, one receive time for every record of a read, the reference's rule for a tie | `prober_tests`; `reactor_tests` |

The watchdog of phase A0 counted waits at one instant, which a reactor with many endpoints
makes rightly and in numbers. For the reactor's tests it now asks whether a turn has done
anything ([decisions/0013](decisions/0013-liveness-watchdog.md)); its limit was not raised.

What the measurements say, all of it provisional since the development machine has two
processors that the client shares with the servers ([validation-a1.md](validation-a1.md),
section 4; [risk-register.md](risk-register.md), R3 and R12):

- The two programs report the same totals beside silent, closing and unreachable servers,
  and neither loses a probe of a healthy endpoint there.
- The Blood build used less processor time and less memory than the reference in each of
  the 52 settings.
- At 10,000 probes a second or fewer neither program missed or delayed a slot in any run.
- At 32,000 probes a second the reactor fell behind its timetables in five of six runs
  where the reference did in two. With a processor to itself it kept up. This is the
  reason the decision for one reactor is recorded as provisional.

## A2: the complete probe engine

The assignment: close the findings of the review of phase A1, add the handshake probe and
`TCP_USER_TIMEOUT`, isolate the output, run without an end and stop on a signal, test all of it
with servers that react and misbehave by a seed, and separate what must hold on any machine
from what only a quiet one can show. [validation-a2.md](validation-a2.md) has the commands
and results.

| Item of the brief | Result | Where |
| --- | --- | --- |
| A2.1 Stale requests | The clock is read again before each write; a slot that has grown older than the timeout is not written, is lost and late once, and uses no XID. No burst follows a pause, since the writes of a turn stay at four | `prober_tests`, the section on slots that grow old; `reactor_a2_tests` |
| A2.1 Fairness | Giving up calls is bounded at 256 to a turn, a ledger grows by a chunk and copies no call, and each budget is counted when it is reached | [0007](decisions/0007-flight-ledger.md); [0008](decisions/0008-concurrency-model.md), "Phase A2" |
| A2.1 Runtime failures | A typed failure, a summary of what was measured, a sentence, and exit status 3 | [0016](decisions/0016-engine-failure.md) |
| A2.1 Resources | Peak ledger, statistics, events, buffers and open files; refusal before the start for memory and for open files | [0014](decisions/0014-resource-policy.md); [capacity.md](capacity.md) |
| A2.2 Handshakes and `TCP_USER_TIMEOUT` | A state machine beside each endpoint, in the same reactor; the option set, read back, and seen at work | [0017](decisions/0017-handshake-probe.md); [0009](decisions/0009-tcp-user-timeout.md) |
| A2.3 The life of an XID | Wrap, duplicates, strangers, late replies, lost connections, failed writes and ledger growth, together and by the hundred reconnections, each slot followed by its number | `reactor_a2_tests`, `flights_tests` |
| A2.4 Output | A writer thread and a bounded queue for each stream; notes left out are counted to the last one; an undelivered summary is a failed run | [0015](decisions/0015-output-isolation.md) |
| A2.5 Runs without an end | Probes until SIGINT, SIGTERM or SIGHUP; nothing that is kept grows with the run | [0018](decisions/0018-continuous-runs.md) |
| A2.6 Servers that react | Servers inside the simulation that answer what reaches them, and 120 that misbehave at random by a seed, beside healthy ones | `reactor_tests` (`Farm`, `Fickle`), `reactor_a2_tests` |
| A2.7 Two suites | `scripts/validate.sh` must pass on any machine; `scripts/validate-performance.sh` keeps the strict limits and says PENDING where a host cannot decide them. **The performance qualification is pending**: no controlled host was available | [validation-a2.md](validation-a2.md) |
| A2.8 Platforms | The three systems' libraries and tools in containers. **Their kernels are outstanding** | [validation-a2.md](validation-a2.md); [risk-register.md](risk-register.md), R18 |

Found on the way, each with a test that failed first:

- a poller that returned at once every time would have spun the loop for ever, since a wait
  with time in it counted as progress;
- the last count of notes that were left out was itself left out when the queue was full at
  the end of a run;
- SIGHUP ended the program without a summary, where the reference handles it;
- the sum of the client's latenesses could overflow within days on a machine far behind, and
  would have ended the monitor.

## A2.1: the corrections of the review

The independent review accepted the architecture of phase A2 and asked for corrections before
its final validation. [validation-a2.md](validation-a2.md) has each finding with what was done
and the results on the final sources.

| Item of the brief | Result | Where |
| --- | --- | --- |
| 1 The performance harness | Exit statuses 0, 1 and 3 from one place, passed on by every script; a missing figure fails; an endpoint without latencies keeps its losses; affinity, quota and what happened during the run decide whether the host was fit | [0019](decisions/0019-performance-verdict.md) |
| 2 The output policy | The owner's: no limit after a natural end, one moment five seconds away after a signal or a failure, the second signal ends it, a watcher that fails is said | [0015](decisions/0015-output-isolation.md); `headless_tests`; `output-and-signals.py` |
| 3 Peak memory | Retained memory, transient peak and resident memory told apart; the budget is held against the peak; 183 endpoints at the extreme settings where it said 184 | [0014](decisions/0014-resource-policy.md); [capacity.md](capacity.md) |
| 4 Handshakes | One attempt for an endpoint in a turn; one rule for the end of the time allowed, with its differences from the reference written down | [0017](decisions/0017-handshake-probe.md); `handshake_tests` |
| 5 The XIDs of a long run | Reuse after 2^32 calls is an open risk with a proposed mitigation and a test that needs no such number of calls. SIGPIPE cannot end the program | [0007](decisions/0007-flight-ledger.md); [risk-register.md](risk-register.md), R19 |
| 6 Final validation | On frozen sources. **The performance qualification and the Ubuntu kernels are pending** | [validation-a2.md](validation-a2.md) |

## What phase A2 leaves

For phase B1, the metadata path, which has been built since: see the next section.

Not tied to a phase:

- **The performance qualification on a controlled host**, with four processors or more and the
  servers on another machine. There is none ([decision 17](decisions/0012-owner-decisions-for-beta.md)),
  so the decision for one reactor stays provisional.
- **The kernels** of Ubuntu 22.04 and 24.04.
- **Scoped IPv6 link-local addresses** as targets.

## B1: the metadata path

The scope below went to the review with phase A2.1, and the owner decided on 2027-01-01 that the
work goes on with it at once ([decision 15](decisions/0012-owner-decisions-for-beta.md)).
[validation-b1.md](validation-b1.md) has the commands and results.

| Step | Result | Where |
| --- | --- | --- |
| 1 The protocol | GETPORT, MNT, UMNT and GETATTR, compared byte for byte with the reference's own code | `portmap`, `mount`, `nfs3`; `export_vectors_tests` |
| 2 Who is asking | AUTH_SYS with the effective ids; a source port below 1024 from one search for all endpoints | `identity`, `connection`; [0021](decisions/0021-source-ports.md) |
| 3 Fetching the file handle | A state machine beside each endpoint, with a limit on every wait. An endpoint without its handle is down, and delays nobody | `root_handle`, `endpoint`; [0020](decisions/0020-export-handle.md) |
| 4 The second timetable | Half an interval behind the first, on one connection, one XID sequence and one ledger | `endpoint`; `export_tests` |
| 5 The planned new connection | From 2^31 calls on a connection is replaced in a moment without calls in flight | `endpoint`; [0022](decisions/0022-planned-reconnection.md) |
| 6 The report | The `getattr` row and the metadata layer | `layers`, `summary` |
| 7 The options | `--export`, `--mount-port` and `--reserved-port` are accepted | `options`, `headless` |

The owner has named a server and an export that may be probed ([decision 16](decisions/0012-owner-decisions-for-beta.md)).

### The scope as it was proposed

**In scope**, in this order, each step with its tests before the next:

1. **The protocol.** Port mapper v2 GETPORT, MOUNT v3 MNT and UMNT, NFSv3 GETATTR: encoding and
   decoding, with every status and every truncated or oversized reply. Vectors come from the
   reference's own code, as for NULL.
2. **Who is asking.** AUTH_SYS with the effective uid and gid and the host name; the reserved
   source port (`bind` before `connect`), and the sentence when that is not permitted.
3. **Fetching the file handle** as a state machine in the reactor: ask the port mapper unless
   `--mount-port` is given, MNT, UMNT, each over a connection of its own with a deadline. A
   server that is silent there delays nobody else. Its own endpoint counts as not connected
   until the handle is there, and the handle is fetched once and kept over reconnections, both
   as in the reference.
4. **The second timetable** on the RPC connection, half an interval behind the first. One XID
   sequence, one ledger, one budget of writes for both. `check_limits` passes 2, and the worst
   case of two timetables is driven through the reactor and held against the search.
5. **The planned new connection** before a connection's XIDs run out (R19), since step 4 changes
   the same code and halves the time until it matters.
6. **The report.** The `getattr` row and the metadata layer of the summary.
7. **The options** `--export`, `--mount-port` and `--reserved-port` are accepted.

**How it is shown to be right:** the reference's fake server extended by the harness for the
three programs; `compare-probe.py` with exports; faulty set-up servers beside healthy
neighbours; the mutation check; the memory and descriptor figures for the third kind of
connection, which the sixteen spare descriptors do not cover.

**Out of scope:** JSON lines, statistics over time, the terminal display, packaging.

**Needed from the owner** before the phase can end: an NFS server and an export that may be
probed, and the word to do so. MNT mounts nothing, but the server notes the client in the list
that `showmount -a` prints until UMNT takes it off again. Everything up to that point can be
built and tested on loopback.
