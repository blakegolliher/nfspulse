# Capacity: what a run needs

What a run can take in memory and in open files, for 1 to 256 endpoints and for the settings
at the ends of what the command line takes; what was measured; and the runs that are refused.
The decision behind it is [decisions/0014](decisions/0014-resource-policy.md). The figures of
the model are functions in `src/capacity.blood`, held to this page by
`src/capacity_tests.blood`.

Two figures are kept apart on this page. **Ledger memory** is what the calls in flight take.
It is the one part that depends on what the servers do, and the 1 GiB budget is for it alone.
**Process memory** is everything the kernel counts for the program: the ledgers, the
statistics, the buffers, the program and the C library. The budget is not a limit on that.

## The parts of a run

| Part | Grows with | At the most | Bounded by |
| --- | --- | --- | --- |
| Ledgers | the calls in flight | the tables below; 1 GiB for all endpoints together | the settings, checked before the run |
| Statistics | the range of the latencies seen | 353 KiB for an endpoint at the default timeout, 88 MiB for 256; and 217 KiB for the run | the timeout: two histograms an endpoint, and one of the client's own lateness |
| Events of a turn | the work of one turn | 88 bytes each, and at most some 1,160 for an endpoint: 256 slots, 256 calls given up, 64 handshakes and the 585 replies that one read can hold. 100 KiB for an endpoint, 26 MiB for 256 that all have that much to report in the same turn; twice that while the vector holding them doubles | the budgets of a turn; the vector is emptied after every turn and keeps its memory, see "After a stall" |
| Output waiting for its reader | notes | 256 texts for each of the two streams, some tens of kilobytes | the queue's length; a note that finds no room is left out and counted |
| Receive buffer | one read and an unfinished record | 16 KiB and 64 KiB for an endpoint | `READ_MAX`, `MAX_RECORD_SIZE` |
| Request buffer | nothing | 44 bytes for an endpoint | one request |
| Handshake | nothing | one socket and 232 bytes for an endpoint | one attempt at a time |
| Threads | nothing | three: one that probes, two that write | |

None of them grows with the length of the run.

## Ledgers: the model

Every endpoint has a ledger of the calls it has sent and not yet seen answered or given up.
A call takes one seat of 48 bytes. Seats come in chunks of 64, 3 KiB each. A ledger that
needs more room gets one more chunk, and nothing it holds is moved: no call is copied and
there is no moment at which an old and a new array exist together, so the figures below are
the peak and not what is left after it. A chunk is given back when it is empty, except one
that is kept for the next time. So a ledger that has held `n` calls at once had at most
`ceil(n / 64) + 2` chunks, and a table that names them.

With `q = timeout / interval` in whole numbers:

| | Calls in one endpoint's ledger |
| --- | --- |
| The server answers | a few: those whose reply is on its way |
| The server answers nothing, the client keeps up | `q + 1`: the calls of one timeout |
| The server answers nothing and the client is held up at the worst moments | at most `2(q + 1) + 4` |
| The same with a second timetable on the connection (the GETATTR probes of phase B1) | at most `4(q + 1) + 4` |

The 4 is the number of calls an endpoint may write in one turn of the reactor. Until phase
A2 the third line was `3(q + 1) + 4`. It went down because a request is no longer written
when its slot has grown older than the timeout since its batch was read.

The last two rows are found by a search over every placement of stalls
(`scripts/ring-bound-search.py`), and the third is reached exactly by a test that drives the
program through such stalls (`prober_tests.blood`: "the stalls that fill the ledger most leave
2q + 2 calls and a turn's writes in it, and each call is lost once").

No probe is ever dropped to keep a ledger small. What bounds the memory is the run that is
refused: before anything is sent, the program works out the worst case for its settings
over all its endpoints, and refuses a run that could need more than 1 GiB for its ledgers.

### One timetable (NULL probes, phase A2)

"In step" is the second row above, "worst case" the third. The chunks and bytes are those of
the worst case.

| Interval | Timeout | In step | Worst case | Chunks | 1 endpoint | 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 3 | 10 | 3 | 9.1 KiB | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 100 ms | 2 s | 21 | 46 | 3 | 9.1 KiB | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 10 ms | 2 s | 201 | 406 | 9 | 27 KiB | 219 KiB | 876 KiB | 2.7 MiB | 6.8 MiB | 38,304 |
| 1 ms | 2 s | 2,001 | 4,006 | 65 | 198 KiB | 1.5 MiB | 6.2 MiB | 19 MiB | 50 MiB | 5,295 |
| 1000 ms | 60 s | 61 | 126 | 4 | 12 KiB | 97 KiB | 387 KiB | 1.2 MiB | 3.0 MiB | 86,703 |
| 100 ms | 60 s | 601 | 1,206 | 21 | 64 KiB | 510 KiB | 2.0 MiB | 6.2 MiB | 16 MiB | 16,448 |
| 10 ms | 60 s | 6,001 | 12,006 | 190 | 576 KiB | 4.5 MiB | 18 MiB | 56 MiB | 144 MiB | 1,820 |
| 1 ms | 60 s | 60,001 | 120,006 | 1,878 | 5.5 MiB | 44 MiB | 178 MiB | 555 MiB | 1.4 GiB (refused) | 184 |

### Two timetables (NULL and GETATTR probes, from phase B1)

| Interval | Timeout | In step | Worst case | Chunks | 1 endpoint | 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 6 | 16 | 3 | 9.1 KiB | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 100 ms | 2 s | 42 | 88 | 4 | 12 KiB | 97 KiB | 387 KiB | 1.2 MiB | 3.0 MiB | 86,703 |
| 10 ms | 2 s | 402 | 808 | 15 | 45 KiB | 363 KiB | 1.4 MiB | 4.4 MiB | 11 MiB | 23,109 |
| 1 ms | 2 s | 4,002 | 8,008 | 128 | 387 KiB | 3.0 MiB | 12 MiB | 38 MiB | 97 MiB | 2,709 |
| 1000 ms | 60 s | 122 | 248 | 6 | 18 KiB | 146 KiB | 582 KiB | 1.8 MiB | 4.5 MiB | 57,653 |
| 100 ms | 60 s | 1,202 | 2,408 | 40 | 122 KiB | 972 KiB | 3.8 MiB | 12 MiB | 30 MiB | 8,630 |
| 10 ms | 60 s | 12,002 | 24,008 | 378 | 1.1 MiB | 9.0 MiB | 36 MiB | 112 MiB | 286 MiB | 914 |
| 1 ms | 60 s | 120,002 | 240,008 | 3,753 | 11 MiB | 89 MiB | 355 MiB | 1.1 GiB (refused) | 2.8 GiB (refused) | 92 |

The default settings (100 ms and 2 s) need 9 KiB for an endpoint, 12 KiB with the second
timetable. The default timeout fits 256 endpoints at every interval. The budget is reached
only where an interval of 1 ms meets a timeout of a minute and many endpoints.

## Statistics

Each endpoint has two histograms, one for its handshakes and one for its NULL probes. They are
the reference's: three significant digits up to the timeout, in pieces of 1024 counts, 8 KiB
each. A piece is allocated when the first latency falls into its range, and a range covers a
doubling of the latency, so a run has a handful of pieces at first and gets one more when a
reply takes longer, or less long, than any before it. What they can come to is fixed by the
timeout:

| Timeout | Pieces in a histogram | 1 endpoint | 100 | 256 |
| ---: | ---: | ---: | ---: | ---: |
| 100 ms | 18 | 289 KiB | 28 MiB | 72 MiB |
| 2 s | 22 | 353 KiB | 35 MiB | 88 MiB |
| 60 s | 27 | 434 KiB | 42 MiB | 109 MiB |

The reference allocates all of it at the start. Statistics over time (windows, history) come
with phase B2 and get their own figures then.

## After a stall

The memory of a run does not grow with its length, but it does remember the longest time that
the machine did not run the program. After a stall of some seconds every endpoint has its
overdue slots to report at once. The vector that takes the events of a turn grows to hold
them, and keeps that size. In runs of 40 seconds with 140 endpoints at 100 ms, the resident
memory beside the statistics was:

| The program was stopped (SIGSTOP) | Events in the fullest turn | Resident memory beside the statistics |
| --- | ---: | ---: |
| not at all | 437 | 3,899 kB |
| once for 1.5 s | 925 | 3,895 kB |
| five times for 1.5 s | 958 | 3,927 kB |
| once for 6 s | 7,243 | 4,519 kB |
| four times for 6 s | 7,634 | 4,559 kB |

Several stalls cost no more than the longest of them. `scripts/soak.py` allows for this by the
number of events in the fullest turn, which the program reports, and for nothing else.

## Open files

Two for each endpoint, its RPC connection and the socket of a handshake, and 16 more:
standard input, output and error, the poller, the descriptor that signals arrive on, and room
for the resolver and the libraries. `scripts/output-and-signals.py` looks at a running program
with 40 endpoints, half of whose servers close their connections all the time, and finds at
most 5 files that are not sockets.

A run that would need more than the process may have open is refused before it starts:

```text
nfspulse: 3 endpoints need 22 open files, two for each endpoint and 16 more, and this process may have 21; raise the limit (ulimit -n 22), or give at most 2 endpoints
```

The usual limit of 1024 is enough for 504 endpoints.

## The run that is refused

A probe every millisecond with 60 seconds to be answered, for 185 endpoints, is the first
that does not fit. The program prints this and ends with status 1, before it has opened a
connection:

```text
nfspulse: a probe every 1 ms with 60000 ms to be answered can leave 120006 calls unanswered at an endpoint, and keeping track of them for 185 endpoints could take 1027 MiB, above the limit of 1024 MiB; give a longer --interval or a shorter --timeout, or at most 184 endpoints
```

With 184 endpoints the same settings run. The reference has no such limit: it would start the
run and grow with it. This is a difference from the reference that the owner has not yet been
asked about; [decisions/0014](decisions/0014-resource-policy.md) gives the reasons and
[compatibility.md](compatibility.md) lists it.

## What was measured

**These are the figures of phase A1**, whose ledger was a ring that doubled. The ledger of phase
A2 is made of chunks, and its runs are outstanding. They will replace this section.

Runs on real sockets against silent servers, which answer nothing, so that every call
stays in its ledger until its timeout. Timeout 60 s, 65 s of probes, then the wait for the
last calls. `scripts/measure-reactor.py --timeout 60000 --seconds 65 --only NAME`; the
ledger's figures come from the instrumented build `build/nfspulse-bench`, the resident
memory from the kernel (`VmHWM`, the most the process has had).

| Endpoints | Interval | Most calls in one ledger (model, in step) | Allocated in the whole run | Most resident memory | For the ledgers by the model | Reference, most resident memory |
| ---: | ---: | --- | --- | ---: | ---: | ---: |
| 1 | 1 ms | 60,008 (60,001) | 27 allocations, 6,306,304 bytes | 5,776 kB | 3,072 kB | 10,052 kB |
| 8 | 1 ms | 60,016 (60,001) | 143 allocations, 50,394,728 bytes | 27,672 kB | 24,576 kB | 40,776 kB |
| 100 | 10 ms | 6,005 (6,001) | 1,251 allocations, 78,922,568 bytes | 36,692 kB | 38,400 kB | 123,908 kB |

- The ledgers held a few calls more than the model's figure for a client in step, as they
  must when a wake-up is a little late, and far fewer than the worst case (180,007 and
  18,007), which needs stalls at the worst moments. The worst case is reached in a test on
  the simulated host and not in these runs.
- "For the ledgers by the model" is the seats of the last ring at 48 bytes: 65,536 seats
  for an endpoint in the first two rows, 8,192 in the third. With a timeout of 500 ms,
  where the ledgers stay small, the same build had 2.5 MiB resident with one endpoint at
  1 ms, about 3 MiB with 8, and 2.8 to 3.5 MiB with 100 at 10 ms. In the first two rows the
  resident memory is the model's figure and that, within 150 kB. In the third it is less
  than the two together, because the last ring was not filled.
- What was allocated in the whole run is about twice the last ring, since each ring is
  copied into one of double the size and then given back. For one endpoint the rings
  account for 6,290,016 of the 6,306,304 bytes, and for 12 of the 27 allocations.
- The reference keeps the same calls in a map and used 1.5 to 3.4 times the memory in these
  runs. That is an observation about these three runs and not a claim about the programs.
- A fourth run, 32 endpoints at 1 ms, says nothing about memory: the fake servers used up
  both processors, the Blood build fell far behind its timetables, and its ledgers never
  held more than 23,505 calls. [decisions/0008](decisions/0008-concurrency-model.md) has
  that run under its limitations.

## What this does not cover

- **The whole process.** The model is of the parts above. The program itself, the C library and
  the stacks of three threads come to some 2.5 to 4 MiB beside them. A kernel with transparent
  huge pages set to `always` may back a thread's stack with one page of 2 MiB, or not, from one
  run to the next.
- **The kernel's memory for the sockets**: two sockets an endpoint at the most, with the
  system's own buffer sizes.
- **The allocator.** Freed chunks go back to the C library, which may keep them for the process.
  Whether the resident memory goes down again after a silent server answers was not measured.
- **The second timetable, MOUNT and GETATTR** of phase B1, beyond the ledger's rows for two.
- **Statistics over time** and what the display of phase C keeps.
