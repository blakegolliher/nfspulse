# 0014. What a run may need in memory: a limit from the settings, checked before the start

State: accepted by the implementer in phase A1. It refuses a few settings that the reference
takes, so it is the project owner's to confirm; see "Conditions to revisit".

## Problem

Every endpoint keeps a ledger of the calls it has sent and not yet seen answered or given up
([0007](0007-flight-ledger.md)). A server that answers keeps the ledger nearly empty. A
server that answers nothing fills it with the calls of one timeout, and a client that is
held up at the wrong moments fills it further.

Phase A0 established how far: `4q + 4` calls, with `q = timeout / interval` in whole
numbers. That figure was for one endpoint, one timetable and the loop of milestone 1. The
review of phase A0 asked for it again: for the reactor, for the second timetable that the
GETATTR probes will add, for many endpoints together, at the extreme settings the command
line takes, and with measured memory beside the calculated. It also asked for an explicit
policy for the whole run, without probes that are silently dropped and without restrictions
that are not written down.

The measurement rules leave little room. A probe that is scheduled gets its outcome; it may
not be left out because a table is full.

## Relevant Rust implementation

`src/prober.rs` keeps a `VecDeque` of outstanding probes for each endpoint's thread. It
grows as it must and has no limit. The samples go to the main thread through an unbounded
channel. The reference never refuses a run for what it could need, and at the extreme
settings its queues grow as this build's ledgers would.

## Blood-native alternatives

1. **No limit**, as the reference: the ring doubles whenever it is full.
2. **A fixed ring**, and a probe that finds it full is not sent and counts as lost. That is
   dropping a scheduled probe to save memory, which the measurement rules forbid, and it
   would show a server as losing probes that the client chose not to send.
3. **A limit that follows from the settings, checked against a budget before the run
   starts.** What the ledger can hold in the worst case is a function of the interval and
   the timeout alone. A run whose endpoints together could need more than the budget is
   refused, in a sentence that says what to change. A run that starts never drops a probe.
4. The same calculation, and a warning instead of a refusal.

## Selected approach

Alternative 3, in `capacity.blood`, applied by `check_limits` in `headless.blood` before
the first socket is opened.

**The limit for one endpoint.** With `q = timeout / interval` in whole numbers and `B` the
most requests an endpoint writes in one turn of the reactor (`SENDS_PER_TURN`, 4):

| | Calls in the ledger at most |
| --- | --- |
| The server answers nothing, the client keeps up | `q + 1` |
| The client is held up, whenever and for however long | `3q + 3 + B` |
| The same with a second timetable on the connection (GETATTR, phase B1) | `6q + 6 + B` |

The second line is smaller than phase A0's `4q + 4` wherever `q` is more than 3, and for a
reason in the design: the reactor gives up overdue calls after every `B` writes, where the
loop of milestone 1 wrote a whole backlog first. A backlog of overdue slots therefore adds
`B` calls to the ledger and not `q`.

**The memory.** A seat of the ring is 48 bytes. The ring has 32 seats at first and doubles
when it is full, so a ledger that has held `n` calls has the next power of two at or above
`n`, and at least 32. It goes back to 32 seats when it is empty.

**The budget.** The ledgers of all endpoints together may need one gibibyte in the worst
case (`LEDGER_BUDGET_BYTES`). `Need.of(endpoints, interval, timeout, timetables)` works out
the figure, and a run above it ends before it starts:

```text
nfspulse: a probe every 1 ms with 60000 ms to be answered can leave 180007 calls unanswered
at an endpoint, and keeping track of them for 100 endpoints could take 1200 MiB, above the
limit of 1024 MiB; give a longer --interval or a shorter --timeout, or at most 85 endpoints
```

(One line in the program; wrapped here.) [capacity.md](../capacity.md) has the figures for
1, 8, 32, 100 and 256 endpoints. In short: every setting fits for up to 85 endpoints; the
default timeout of two seconds fits 256 endpoints at any interval, and 2,730 at the
shortest; and the longest timeout fits 256 endpoints at an interval of 10 ms or more. Only
the shortest intervals together with the longest timeouts and many endpoints are refused.

**Until the histograms.** A run keeps the latency of every answered probe, eight bytes
each, until it prints its summary. A run may therefore have 8,000,000 probes in all
(`MAX_PROBES`, 64 MB), counted over its endpoints, and one with more is refused by name.
This is a limit of the present build and not a part of the policy: the histograms of phase
B2 take it away.

## Reasoning

- The limit is known before the run, so the decision can be made where it costs nothing:
  no probe has been sent, and the user is told which option to change.
- Nothing is dropped in a run that starts. The ledger of such a run cannot grow past what
  was checked, so there is no moment at which the program would have to choose between
  memory and a measurement.
- A budget in bytes over all endpoints is the figure that matters to the machine. A limit
  on each of the three settings separately would forbid combinations that are harmless.
- One gibibyte is far above what any ordinary run needs (6 KiB an endpoint at the default
  settings), and it is what a monitoring program can be allowed to take at the very worst.

## Tradeoffs

- **A difference from the reference.** The reference starts a run of 100 endpoints at 1 ms
  with a timeout of 60 s. This build refuses it. Such a run sends 100,000 probes a second,
  and is refused for what it could need if every server fell silent and the client was held
  up twice at the worst moments; with servers that answer it would need almost nothing.
- The check is by the worst case and not by what is likely, so it is strict where it bites.
- The figure moves with the program: a larger seat, or more writes in a turn, changes what
  is refused. `capacity_tests.blood` pins the seat at 48 bytes and fails when it changes.

## Evidence

- `scripts/ring-bound-search.py` visits every state that any placement of stalls, lost
  connections and slots lost without a write can reach on a model of the reactor's turn,
  for 16 small settings with one timetable and 8 with two. The most calls it finds is
  `q + 1 + ceil(2 * timeout / interval) + min(B, q + 1)` in every setting with one
  timetable, which is never more than `3q + 3 + B` and equals it when the timeout is just
  short of a whole number of intervals. With two timetables it finds no more than
  `6q + 6 + B`.
- `prober_tests.blood`, "the stalls that fill the ledger most...": the placement of stalls
  that the search gives for a probe every 10 ms with 59 ms to be answered, driven through
  the reactor on the simulated host. The ledger holds 22 calls at its fullest, which is
  `3q + 3 + B` exactly, and every one of the 22 slots gets its one sample. Two more tests
  there drive the worst cases of phase A0 through the reactor and find 28 and 63 calls
  where the loop of milestone 1 held 37 and 79.
- `capacity_tests.blood`: a ledger filled to the worst case of a setting has the seats the
  model says and gives them back when it is empty; what it allocates is its seats at 48
  bytes each and eight bytes for each ring (counted by the allocator, `std.perf.heap_bytes`);
  and the budget lets through and refuses the counts of endpoints stated above.
- Resident memory of whole runs is in [capacity.md](../capacity.md), measured with silent
  servers.

## Known limitations

- The limit is established on a model and by tests that drive the worst case the model
  finds. It is not a proof about the program's text. The model is written to allow more
  than the program does (a turn may write fewer calls than its budget, any slot may be lost
  without a write, the ring may be emptied at any write), so that an error in reading the
  program is more likely to make the figure too large than too small.
- With two timetables the search checks the bound and not an exact formula, and no test
  drives it through the reactor, because the reactor has one timetable until phase B1.
- The budget covers the ledgers. What else an endpoint holds is small and fixed: its reply
  buffer grows to the largest read (16 KiB) plus an unfinished record (64 KiB at most), and
  the kernel's socket buffers are not counted at all.
- 8,000,000 probes is nine days for one endpoint at the default interval, and 80 seconds for
  100 endpoints at 1 ms.

## Conditions to revisit

- **The project owner's decision.** Refusing settings that the reference takes is a change
  of behaviour. If the owner prefers the reference's behaviour, alternative 4 is a change of
  one line: print the sentence and go on. The budget's size is the owner's to set as well.
- If a seat is made smaller. It holds four 64-bit numbers of which two can be worked out
  from the others (the slot's time from its number, the deadline from the time of sending),
  so 24 bytes would do, and every figure above would halve.
- When phase B1 adds the GETATTR timetable: `check_limits` must pass 2 for the timetables,
  and a test must drive the worst case of two timetables through the reactor.
- When phase B2 adds the histograms: `MAX_PROBES` goes.
