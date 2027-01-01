# 0008. One reactor for all endpoints

State: **selected in phase A1 and built; retained by the project owner for phase A2;
provisional until it is measured on a controlled host.** The RPC probes, the handshakes and
the signals run on it. What is provisional is one question that this machine cannot settle:
at what rate one thread stops keeping its timetables when it does not have a processor to
itself. "Known limitations" says what was seen, "Conditions to revisit" what would change the
decision, and "Phase A2" what has changed since. The sections between describe phase A1.

## Problem

The complete program probes many endpoints at once, each with an RPC connection and, from
phase A2, a handshake probe; a name that resolves to many addresses gives one endpoint for
each, and the design should hold for a hundred or more. An endpoint that is slow, silent or
dead must not disturb the probing of another; every probe must leave on schedule; and a
failure must stay with its endpoint. The brief asks that Blood's structured concurrency be
considered, that the thread-for-each-worker design not be copied mechanically, and that
there be no unbounded queue.

## Relevant Rust implementation

Two OS threads for each endpoint (RPC prober, handshake prober), started detached and never
joined. Each owns its sockets and nothing else. One unbounded `mpsc` channel carries every
sample, link change and note to the main thread, which owns all state. A panic in any thread
ends the process, because a run that lost a thread would wait for ever. With a hundred
endpoints that is two hundred threads, each asleep nearly all the time.

Why threads: in Rust's standard library, a thread is the unit that can wait on one socket
with a deadline; and `connect_timeout` blocks, so each handshake needs a thread to block in.

## Blood-native alternatives

1. **A task for each prober** under `std.tasks` with a scope, and a channel to the owner of
   the state. The nearest to the reference. Structured: the scope joins or cancels its
   tasks, so "a prober died and nobody noticed" cannot happen.
2. **One reactor.** One loop, one `std.sys.Poll`, every socket registered in it. One wait,
   until the earliest moment at which any endpoint has something to do. Each endpoint is a
   value (its timetable, its ledger, its assembler, its connection) that the loop steps
   when its socket is ready or its time has come. A connection is opened without blocking
   (`std.sys.Net.connect_start`, then `connect_finish` when the socket becomes writable).
3. **A few reactors**, each with a share of the endpoints and a thread of its own, as tasks
   in one scope, with a bounded hand-over of samples to the owner of the state.

## Selected approach

Alternative 2. [architecture.md](../architecture.md) describes what was built; in short:

- `endpoint.Endpoint` is a state machine that never waits. It has the seven things the brief
  lists for each endpoint and shares none of them: its timetable, its connection and the
  state of it, its record assembler, its ledger of calls in flight, its deadlines, its
  counts, and its XIDs.
- `reactor.Reactor` owns the poller and the endpoints. A turn lets every endpoint do what is
  due, waits once for the earliest moment any of them named, reads once from every socket
  that is ready, and then decodes what was read.
- What an endpoint may do in one turn is bounded: four writes, 256 slots, one read of
  16 KiB. An endpoint with more to do is served again in the next turn, after the others,
  and the turn begins with a different endpoint each time.
- A batch of due slots keeps the clock reading it began with across turns, and a reply ends
  at the clock reading taken right after the read that brought it, so the bounds change
  when work is done and never what is measured.
- Samples leave the reactor in a vector that the caller owns and empties after every turn.
  There is one thread, so there is no queue between threads to bound.

Alternative 3 stays the fallback, and is sketched under "Conditions to revisit".

## Reasoning

- All state has one owner without locks, which is the property the reference built its
  channel to get, and the unbounded channel disappears instead of being replaced by a
  bounded one with a policy for when it is full.
- The whole reactor runs on the simulated host, many endpoints included, with exact times.
  Every rule of fairness and independence below is a test with nanosecond expectations. A
  design with threads cannot be tested that way: which thread runs when is not the test's to
  say.
- Independence is not given by the operating system here, so it had to be built and shown:
  no step blocks, every step has a bound, a failure is a value that its own endpoint
  handles, and a poller event is matched to a connection and not to a descriptor number.
- Signals fit the same wait (`std.sys.Signals` gives a descriptor for the poller), and so
  will the handshake probes of phase A2 and the terminal's input later.

Structured tasks (alternative 1) were not built. The brief asks for them, or for several
reactors, to be evaluated "if evidence shows that a single reactor introduces unacceptable
scheduling bias, resource consumption or cross-endpoint interference". The deterministic
tests show no interference and no bias, and the reactor used less processor time and less
memory than the reference's threads in every setting that was measured. The measurements
do show one thing against it: at 32,000 probes a second on two processors that it shares
with the servers, the one thread falls behind its timetables where the reference's
thirty-two mostly do not. Several reactors were therefore tried in the cheapest way there
is, as several processes of the program with a share of the endpoints each. That helped in
some runs and not in others, so it is no answer on this machine either. Both are under
"Known limitations", and the decision is left provisional for that reason.

## Tradeoffs

- **One thread bounds the rate, and gets one thread's share of a busy machine.** Every probe
  costs the client some processor time, and one thread has one processor's worth at the
  most. Where processors are short, the reference's many threads, each asleep most of the
  time, appear to be served sooner than one thread that is always at work.
- **A stall of the one thread delays every endpoint at once.** In the reference the
  scheduler can still run some threads. Both programs then report late sends, and neither
  hides the stall.
- **Fairness is the program's job.** It is a rule to keep with every change, not a property
  of the platform (`AGENTS.md`).

## Evidence

[validation-a1.md](../validation-a1.md) has the commands and the whole of each result.

**Deterministic tests.** `src/reactor_tests.blood` runs the whole reactor against several
simulated servers, with a virtual clock and expectations to the nanosecond: 34 tests, with
5 more in `src/endpoint_tests.blood`. For the eleven situations the brief names:

| Situation | Tests (by their first words) |
| --- | --- |
| Two healthy endpoints, independent timetables | "two healthy endpoints keep their own timetables" |
| A healthy and a stalled endpoint | "a server that answers nothing loses its own probes"; "a server that has stopped reading loses its connection at each call" |
| A healthy and an unreachable endpoint | "an address where nothing listens"; "an address that does not answer a connection attempt" |
| A server that keeps disconnecting | "a server that keeps hanging up is reconnected each time"; "what a server had sent of a reply when it hung up" |
| Replies out of order | "replies out of order on several endpoints" |
| Deadlines at the same moment | "four endpoints whose deadlines fall at the same moments"; "replies that reach three endpoints at their deadlines exactly all count" |
| Fragmented streams | "replies that arrive in pieces on several connections" |
| Malformed records | "a record that is no reply ends its own connection only" |
| A long stall, then recovery | "after a stall of half a second"; "a hundred thousand overdue slots"; "after a stall the overdue calls leave four to an endpoint in each turn" |
| Cleanup and stale poller events | four tests that begin "an event" or "events", and "an endpoint that is finished gives its connection back at once" |
| Sustained operation | "thirty seconds of probing three servers leave no more behind than the first second" |

Independence is tested as an equality: the samples of the healthy endpoint beside a faulty
one are the samples it has beside a healthy one, and each is also checked against the
figure worked out by hand. Every counted run asserts one outcome for every slot.

**A check of the tests.** `scripts/mutation-check.py` plants defects in the program one at a
time and expects a test to fail for each. Of its 180 defects, 74 are in the engine
(`endpoint.blood`, `reactor.blood`, `prober.blood`). The first run over the new modules
found 17 that no test caught, 5 of them by making a run spin, and the complete run at the
end found 3 more. Each has a test now; the spinning ones also led to the contract in the
reactor's turn. On the sources of this phase all 180 are caught, none by a time limit.

**Measurements on real sockets** (`scripts/measure-reactor.py`; both programs against the
same fake servers on loopback addresses; 5 s of probes for each setting, timeout 500 ms). All
of it is provisional: two processors, shared with the servers and with other work.

- *Accounting.* In the four settings that mix healthy, silent, closing and unreachable
  endpoints, both programs report the same totals (for example 16,000 probes and 5,660 lost
  with 32 endpoints at 10 ms), and neither loses a probe of a healthy endpoint.
- *Keeping the timetable.* The script checks every slot at the servers: each server must
  have seen a call for every slot, in order, none far behind. At 10,000 probes a second or
  fewer, no run of either program failed that check: 1 and 8 endpoints at every interval,
  32 and 100 endpoints at 10 ms, 100 ms and 1000 ms, with healthy, delayed and silent
  servers, with and without a processor set aside for the client.
- *Processor time.* The Blood build used less than the reference in all 52 settings, in both
  runs of the matrix. Where the reference used enough to compare (more than 0.05 s), the
  Blood build used between a fifth and nine tenths as much, and 0.57 and 0.60 times as much
  in the middle setting of the two runs (for example 22 % of a processor against 37 % for 8
  endpoints at 1 ms, and 24 % against 44 % for 100 endpoints at 10 ms).
- *Memory.* The most resident memory of the Blood build was between 2.3 and 6.2 MiB in the
  matrix. The reference's grows with its threads: 4 to 8 MiB with one endpoint, 7 to 12
  with 8, 20 to 29 with 32 and 55 to 91 with 100.
- *32,000 probes a second* (32 endpoints at 1 ms). With a processor to itself the reactor
  keeps up: in six runs calls reached the servers 0.04 to 0.4 ms behind their slots at the
  median, 3 to 18 % of the sends were late, and it used 24 to 43 % of its processor. Two of
  the six still failed the slot check, each for a few calls that the client wrote at most
  20 ms late and that a server's thread read 300 to 465 ms late; the servers share the
  other processor in these runs. The reference failed it in three of its six. Sharing both
  processors with the servers, the reactor does not keep up; see "Known limitations".

## Phase A2

The brief of phase A2 keeps the one reactor and rules out several, and asks for what follows
from that to be finished.

- **Every step of a turn has a bound now.** Phase A1 bounded writes, slots and reads. Giving
  up the calls of a lost connection or after a stall was one step of any length, and growing
  a ledger copied it. Both are done in pieces ([0007](0007-flight-ledger.md)). The list of
  bounds is in [architecture.md](../architecture.md); how often each was reached is counted
  and shown by `scripts/measure-reactor.py`.
- **A batch spread over turns no longer sends requests that are too old.** This was the last
  of the limitations below, and the review's first finding.
- **The simulated clock cannot show what work costs.** It stands still while the program
  computes, so a reactor that did all of its work in one turn would pass the tests of phase
  A1. `reactor_a2_tests.blood` therefore has a test that charges the client's clock for each
  event. It shows both: without the charge the clock sees no difference between one turn and
  six, and with it the healthy endpoint waits for 256 of a neighbour's 1,500 lost calls and
  not for all.
- **Output is no longer written by this thread** ([0015](0015-output-isolation.md)), which
  takes back one of the tradeoffs below. The two writer threads hold no state of the run.
- **A failure of the loop is an outcome of its own** ([0016](0016-engine-failure.md)).
- **The handshakes did not need a thread** ([0017](0017-handshake-probe.md)).

[validation-a2.md](../validation-a2.md) has the measurements of this phase, and what they can
and cannot say on a machine with two processors.

## Known limitations

- **At 32,000 probes a second on a shared machine the reactor falls behind, and the
  reference mostly does not.** Without a processor set aside, five of the six runs with 32
  endpoints at 1 ms failed the slot check for the Blood build (in four of them calls were
  78 ms to 1 s behind their slots at the median, and one lost 20,250 probes through lateness
  alone), against two of six for the reference. The reactor was then using between a quarter
  and a third of a processor, no more than it uses at that rate when it keeps up, and it
  does not wait while a slot is overdue: it was waiting to be run. The explanation that
  fits is that the kernel shares two processors by thread among the reactor's one and the
  servers' sixty-four; no trace of the scheduler was taken. With a processor to itself the
  reactor keeps up at the same rate (two of six such runs still failed the check, for a few
  calls each; see "Evidence"), which is why this is read as the sharing of the machine and
  not as a ceiling of the design. It is still a property of the design: one thread gets
  one thread's share.
- **Several reactors are not a certain cure.** As two or four processes with a share of the
  endpoints each, the Blood build passed the slot check in four of those six runs and
  failed in two; the reference, run the same way, failed in five. In the harshest run
  (32 silent servers, 1 ms, a timeout of 60 s, during which the fake servers used 1.6
  processors for minutes) the one reactor got 9 % of a processor, took 302 s where the
  reference took 125 s, and wrote calls up to 178 s behind their slots. As four processes
  it took 149 s and was at most 24 s behind. The reference was not held up.
- **100,000 probes a second is beyond this machine for both programs.** Every run with 100
  endpoints at 1 ms failed the slot check for both, with a processor set aside or without.
  With servers that answer, the Blood build lost between 11 % and 69 % of its probes to
  lateness and the reference between 0.5 % and 50 %.
- **The fake servers are part of these figures.** They run on the same two processors, with
  two threads for each connection, and a silent one keeps every unanswered call in a list
  that it goes through at each new call. The runs with silent servers at high rates measure
  that as much as either client.
- **The machine was not ours alone.** The terminal program of the session that ran the
  measurements used about 4 % of a processor throughout, and in some runs up to 3.6 s of
  processor time went to programs that started and ended within the run. The script marks
  every run in which others used more than a twentieth of a processor, and it marked most.
- **A stall of the one thread delays every endpoint at once.** In phase A1 a call could
  moreover be written long after the clock reading that had found it in time; phase A2 reads
  the clock again before each write.
- **What the simulated clock cannot see.** Time stands still in the tests while the reactor
  computes. That replies are read from every ready socket before any is decoded is tested
  through the clock readings of the reads, with a simulated cost for a read; the cost of
  decoding itself is not in any test.
- `SENDS_PER_TURN = 4` and `SLOTS_PER_TURN = 256` are reasoned, not tuned: the first is
  part of the ledger's bound ([0014](0014-resource-policy.md)), the second keeps a turn
  short after a stall. No measurement here says that other values would do better or worse.

## Conditions to revisit

1. **Measurements on a controlled host.** Four or more processors that nothing else uses,
   the servers on another machine, and the matrix of `scripts/measure-reactor.py` as it is.
   If the one reactor keeps every timetable there that the reference keeps, the decision
   stands. This has to be done before the decision is called final, and before any claim
   about performance is made in public.
2. **A rate the product must hold.** The default interval with 256 endpoints is 2,560 probes
   a second, a quarter of what passed here in every run. If the owner names a higher rate
   that must hold on a busy machine, the design has to be measured against it.
3. **Several reactors**, if either of the above goes against the one. The endpoints are dealt
   out by their index to K reactors, each with a poller and a thread of its own, as tasks
   in one `std.tasks` scope. An endpoint stays with its reactor for the whole run, so
   nothing about an endpoint changes: `Endpoint` already shares nothing. What is new is the
   way out for the samples, which today is a vector the caller empties after each turn and
   would become a bounded hand-over to the one owner of the statistics, with a rule for
   when it is full that loses no sample. The simulated host runs one thread, so the tests
   would keep driving one reactor at a time, and what the threads add would need tests of
   its own on real sockets. `--split` of the measuring script runs the program as K
   processes and gives a first figure for what K reactors could gain.
4. **The terminal display** of phase B3 reads the keyboard and draws in the same thread. If
   drawing can hold up a turn for longer than the shortest interval allows, the display
   gets a thread and the hand-over of item 3.
