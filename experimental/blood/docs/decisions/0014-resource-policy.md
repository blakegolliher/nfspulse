# 0014. What a run may need in memory: a limit from the settings, checked before the start

State: accepted by the implementer in phase A1; the figures are those of phase A2, which
lowered them and added the limit on open files. The review of phase A2 accepted the budget of
1 GiB and the sixteen spare descriptors as provisional policies of the beta, and found that
the figures left out the second table of a growing ledger. They count it since phase A2.1.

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

1. **No limit**, as the reference: the ledger grows whenever it is full.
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
| The client is held up, whenever and for however long | `2q + 2 + B` |
| The same with a second timetable on the connection (GETATTR, phase B1) | `4q + 4 + B` |

The second line has come down twice, each time for a reason in the design. Phase A0 had
`4q + 4`. The reactor of phase A1 gives up overdue calls after every `B` writes, where the
loop of milestone 1 wrote a whole backlog first, so a backlog adds `B` calls and not `q`:
`3q + 3 + B`. Since phase A2 no request is written when its slot is older than the timeout by
the clock of that moment. A call in the ledger is therefore at most two timeouts from its
slot, one before its write and one after, and the slots of two timeouts are `2q + 2`.

**The memory.** A seat is 48 bytes, and seats come in chunks of 64. A ledger that holds `n`
calls has at most `ceil(n / 64) + 2` chunks, one of them kept for the next time, and a table
of 24 bytes for each chunk whose length is a power of two. Growing moves no call. But the table
is replaced by one of double the size when it is full, and for that moment there are two. The
budget is held against that peak (`flights.peak_bytes_for`), for every endpoint. What a ledger
retains after the moment is less, by the smaller table.

**The budget.** The ledgers of all endpoints together may need one gibibyte in the worst
case (`LEDGER_BUDGET_BYTES`). `Need.of(endpoints, interval, timeout, timetables)` works out
the figure, and a run above it ends before it starts:

```text
nfspulse: a probe every 1 ms with 60000 ms to be answered can leave 120006 calls unanswered
at an endpoint, and keeping track of them for 184 endpoints could take 1026 MiB, above the
limit of 1024 MiB; give a longer --interval or a shorter --timeout, or at most 183 endpoints
```

(One line in the program; wrapped here.) [capacity.md](../capacity.md) has the figures for
1, 8, 32, 100 and 256 endpoints. In short: every setting fits for up to 183 endpoints; the
default timeout of two seconds fits 256 endpoints at any interval, and 5,256 at the
shortest; and the longest timeout fits 256 endpoints at an interval of 10 ms or more. Only
the shortest intervals together with the longest timeouts and many endpoints are refused.

**Open files** (phase A2). A run needs two for each endpoint and 16 more. One that would need
more than the process may have open (`/proc/self/limits`) is refused in the same way, with
the figure and what to do. Without this a run that is given too many endpoints finds out one
connection at a time, and would report servers as down for a limit of its own machine.

**No limit on the length of a run.** Until phase A1 a run kept every latency and could have
8,000,000 probes at the most. The histograms took that away
([0018](0018-continuous-runs.md)).

**The budget is for the ledgers alone.** [capacity.md](../capacity.md) has what else a process
holds. None of it depends on what the servers do but the statistics, and those have a ceiling
that the timeout fixes.

## Reasoning

- The limit is known before the run, so the decision can be made where it costs nothing:
  no probe has been sent, and the user is told which option to change.
- Nothing is dropped in a run that starts. The ledger of such a run cannot grow past what
  was checked, so there is no moment at which the program would have to choose between
  memory and a measurement.
- A budget in bytes over all endpoints is the figure that matters to the machine. A limit
  on each of the three settings separately would forbid combinations that are harmless.
- One gibibyte is far above what any ordinary run needs (9 KiB an endpoint at the default
  settings), and it is what a monitoring program can be allowed to take at the very worst.

## Tradeoffs

- **A difference from the reference.** The reference starts a run of 200 endpoints at 1 ms
  with a timeout of 60 s. This build refuses it. Such a run sends 200,000 probes a second,
  and is refused for what it could need if every server fell silent and the client was held
  up twice at the worst moments; with servers that answer it would need almost nothing.
- The check is by the worst case and not by what is likely, so it is strict where it bites.
- The figure moves with the program: a larger seat, or more writes in a turn, changes what
  is refused. `capacity_tests.blood` pins the seat at 48 bytes and fails when it changes.

## Evidence

- `scripts/ring-bound-search.py` visits every state that any placement of stalls, lost
  connections and slots lost without a write can reach on a model of the reactor's turn,
  for small settings with one timetable and with two. The most calls it finds is
  `ceil(2 * timeout / interval) + min(B, q + 1)` in every setting with one timetable, which is
  never more than `2q + 2 + B` and equals it when the timeout is just short of a whole
  number of intervals. With two timetables it finds no more than `4q + 4 + B`. The script can also be told to search a model whose
  check before the write is one interval too lenient, and then finds more in every setting, so
  it does see the rule it is about.
- `prober_tests.blood`, "the stalls that fill the ledger most...": the placement of stalls
  that the search gives for a probe every 10 ms with 59 ms to be answered, driven through
  the reactor on the simulated host. The ledger holds 16 calls at its fullest, which is
  `2q + 2 + B` exactly, and every slot gets its one sample.
- `capacity_tests.blood`: a ledger filled to the worst case of a setting has the seats the
  model says and gives them back when it is empty; what the allocator counted for it
  (`std.perf.heap_bytes`) is no more than the retained figure and the one smaller table, in
  pieces no larger than a chunk or the table;
  `flights_tests.blood`: the ledger's own peak is the model's to the byte when its table
  doubles from 256 to 512 places, and never above it in random play;
  and the budget lets through and refuses the counts of endpoints stated above.
- Resident memory of whole runs is in [capacity.md](../capacity.md), measured with silent
  servers.

## Known limitations

- The limit is established on a model and by tests that drive the worst case the model
  finds. It is not a proof about the program's text. The model is written to allow more
  than the program does (a turn may write fewer calls than its budget, any slot may be lost
  without a write, the ledger may be emptied at any write), so that an error in reading the
  program is more likely to make the figure too large than too small.
- With two timetables the search checks the bound and not an exact formula, and no test
  drives it through the reactor, because the reactor has one timetable until phase B1.
- The budget covers the ledgers. What else an endpoint holds is small and fixed: its reply
  buffer grows to the largest read (16 KiB) plus an unfinished record (64 KiB at most), and
  the kernel's socket buffers are not counted at all.

## Conditions to revisit

- **Before the first release that is not a beta.** The budget, the refusal before the start and
  the sixteen spare descriptors are accepted for the beta and provisional. Refusing settings
  that the reference takes is a change of behaviour. Alternative 4 would be a change of one
  line: print the sentence and go on.
- If a seat is made smaller. It holds four 64-bit numbers of which two can be worked out
  from the others (the slot's time from its number, the deadline from the time of sending),
  so 24 bytes would do, and every figure above would halve.
- When phase B1 adds the GETATTR timetable: `check_limits` must pass 2 for the timetables,
  and a test must drive the worst case of two timetables through the reactor.
