# Capacity: what a run needs

What a run can take in memory and in open files, for 1 to 256 endpoints and for the settings
at the ends of what the command line takes; what was measured; and the runs that are refused.
The decision behind it is [decisions/0014](decisions/0014-resource-policy.md). The figures of
the model are functions in `src/capacity.blood`, held to this page by
`src/capacity_tests.blood`.

Three figures for memory are kept apart on this page.

| Figure | What it is | Where it comes from |
| --- | --- | --- |
| **Retained** | What a ledger keeps between two operations while it holds its most calls: its chunks and the table that names them | `flights.retained_bytes_for`; the ledger's own `bytes()` |
| **Transient peak** | The most a ledger has at any moment, in the middle of an operation too: the retained memory, and a second table while the table doubles | `flights.peak_bytes_for`; the ledger's own `most_bytes()`. The 1 GiB budget is held against this one |
| **Resident memory of the process** | Everything the kernel counts for the program (`VmRSS`, and `VmHWM` for the most): the ledgers, the statistics, the buffers, the program, the C library and what its allocator keeps | measured; the budget is not a limit on it |

The ledgers are the one part that depends on what the servers do, and the budget is for them
alone.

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
A call takes one seat of 48 bytes. Seats come in chunks of 64, 3 KiB each, and a table names
the chunks, 24 bytes for each place. A ledger that needs more room gets one more chunk, and
no call is ever copied. A chunk is given back when it is empty, except one that is kept for
the next time. So a ledger that has held `n` calls at once had at most `ceil(n / 64) + 2`
chunks, and a table whose length is the next power of two, from 4 on.

**Growing.** When the chunks no longer fit, the table is replaced by one of double the size.
For that moment there are two tables, and the model counts both: the peak is the retained
memory and a table of half the final size. That is between nothing and 0.8 % more in the
tables below. Until the review of phase A2 this page said that no old and new array ever
exist together. That was true of the calls and wrong for the table.

**Shrinking.** When the last call of a grown ledger has gone, its table is replaced by one of
the first size, 96 bytes. The ledger has two chunks at the most by then, so this moment is
far below the peak.

**Ending.** Letting go of a ledger allocates nothing.

With `q = timeout / interval` in whole numbers:

| | Calls in one endpoint's ledger |
| --- | --- |
| The server answers | a few: those whose reply is on its way |
| The server answers nothing, the client keeps up | `q + 1`: the calls of one timeout |
| The server answers nothing and the client is held up at the worst moments | at most `2(q + 1) + 4` |
| The same with a second timetable on the connection (the GETATTR probes of a run with an export) | at most `4(q + 1) + 4` |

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

### One timetable (NULL probes: a run without an export)

"In step" is the second row above, "worst case" the third. The chunks and the memory are those
of the worst case, in bytes for one endpoint. The columns for several endpoints are the
peak times their number. That is more than one reactor can need, which has only one ledger at
a time in the moment of doubling.

| Interval | Timeout | In step | Worst case | Chunks | Retained, 1 endpoint | Peak, 1 endpoint | Peak, 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 3 | 10 | 3 | 9,312 | 9,312 | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 100 ms | 2 s | 21 | 46 | 3 | 9,312 | 9,312 | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 10 ms | 2 s | 201 | 406 | 9 | 28,032 | 28,224 | 220 KiB | 882 KiB | 2.7 MiB | 6.9 MiB | 38,043 |
| 1 ms | 2 s | 2,001 | 4,006 | 65 | 202,752 | 204,288 | 1.6 MiB | 6.2 MiB | 19 MiB | 50 MiB | 5,256 |
| 1000 ms | 60 s | 61 | 126 | 4 | 12,384 | 12,384 | 97 KiB | 387 KiB | 1.2 MiB | 3.0 MiB | 86,703 |
| 100 ms | 60 s | 601 | 1,206 | 21 | 65,280 | 65,664 | 513 KiB | 2.0 MiB | 6.3 MiB | 16 MiB | 16,352 |
| 10 ms | 60 s | 6,001 | 12,006 | 190 | 589,824 | 592,896 | 4.5 MiB | 18 MiB | 57 MiB | 145 MiB | 1,811 |
| 1 ms | 60 s | 60,001 | 120,006 | 1,878 | 5,818,368 | 5,842,944 | 45 MiB | 178 MiB | 557 MiB | 1.4 GiB (refused) | 183 |

### Two timetables (NULL and GETATTR probes: a run with an export)

| Interval | Timeout | In step | Worst case | Chunks | Retained, 1 endpoint | Peak, 1 endpoint | Peak, 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 6 | 16 | 3 | 9,312 | 9,312 | 73 KiB | 291 KiB | 909 KiB | 2.3 MiB | 115,307 |
| 100 ms | 2 s | 42 | 88 | 4 | 12,384 | 12,384 | 97 KiB | 387 KiB | 1.2 MiB | 3.0 MiB | 86,703 |
| 10 ms | 2 s | 402 | 808 | 15 | 46,464 | 46,656 | 364 KiB | 1.4 MiB | 4.4 MiB | 11 MiB | 23,014 |
| 1 ms | 2 s | 4,002 | 8,008 | 128 | 396,288 | 397,824 | 3.0 MiB | 12 MiB | 38 MiB | 97 MiB | 2,699 |
| 1000 ms | 60 s | 122 | 248 | 6 | 18,624 | 18,720 | 146 KiB | 585 KiB | 1.8 MiB | 4.6 MiB | 57,358 |
| 100 ms | 60 s | 1,202 | 2,408 | 40 | 124,416 | 125,184 | 978 KiB | 3.8 MiB | 12 MiB | 31 MiB | 8,577 |
| 10 ms | 60 s | 12,002 | 24,008 | 378 | 1,173,504 | 1,179,648 | 9.0 MiB | 36 MiB | 112 MiB | 288 MiB | 910 |
| 1 ms | 60 s | 120,002 | 240,008 | 3,753 | 11,627,520 | 11,676,672 | 89 MiB | 356 MiB | 1.1 GiB (refused) | 2.8 GiB (refused) | 91 |

The default settings (100 ms and 2 s) need 9 KiB for an endpoint, 12 KiB with the second
timetable. The default timeout fits 256 endpoints at every interval. The budget is reached
only where an interval of 1 ms meets a timeout of a minute and many endpoints.

## Statistics

Each endpoint has two histograms, one for its handshakes and one for its NULL probes, and a
third for GETATTR in a run with an export. They are the reference's: three significant digits up to the timeout, in pieces of 1024 counts, 8 KiB
each. A piece is allocated when the first latency falls into its range, and a range covers a
doubling of the latency. The table is for two; with an export it is half as much again. A run has a handful of pieces at first and gets one more when a
reply takes longer, or less long, than any before it. What they can come to is fixed by the
timeout:

| Timeout | Pieces in a histogram | 1 endpoint | 100 | 256 |
| ---: | ---: | ---: | ---: | ---: |
| 100 ms | 18 | 289 KiB | 28 MiB | 72 MiB |
| 2 s | 22 | 353 KiB | 35 MiB | 88 MiB |
| 60 s | 27 | 434 KiB | 42 MiB | 109 MiB |

The reference allocates all of it at the start.

## The seconds that wait for their line

A run with `--json` keeps the latencies of the seconds whose line is not written yet: 8 bytes for
each probe. A second waits for the timeout of its last probe, so an endpoint keeps at most about

    (timeout + 2 s) / interval * 8 bytes

for each kind of probe. At the default settings that is 320 bytes, and a megabyte at an interval of
1 ms and a timeout of a minute. Lines that are made and not read wait in the queue of standard
output, 256 MiB at the most ([decisions/0023](decisions/0023-json-lines.md)). Neither is part of
the budget that a run is checked against.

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

A probe every millisecond with 60 seconds to be answered, for 184 endpoints, is the first
that does not fit. The program prints this and ends with status 1, before it has opened a
connection:

```text
nfspulse: a probe every 1 ms with 60000 ms to be answered can leave 120006 calls unanswered at an endpoint, and keeping track of them for 184 endpoints could take 1026 MiB, above the limit of 1024 MiB; give a longer --interval or a shorter --timeout, or at most 183 endpoints
```

With 183 endpoints the same settings run. The reference has no such limit: it would start the
run and grow with it. The review of phase A2 accepted the limit and the sixteen spare
descriptors as provisional policies of the beta; [decisions/0014](decisions/0014-resource-policy.md)
gives the reasons and [compatibility.md](compatibility.md) lists the difference.

## What was measured

Runs on real sockets against silent servers, which answer nothing, so that every call stays in its
ledger until its timeout. Timeout 60 s, 65 s of probes, then the wait for the last calls.
`scripts/measure-reactor.py --timeout 60000 --seconds 65 --only NAME` on the final sources of phase
A2.1. The ledger's and the statistics' figures come from the instrumented build
`build/nfspulse-bench`, the resident memory from the kernel (`VmHWM`, the most the process has had).
One run of each.

| Endpoints | Interval | Most calls in one ledger (model, in step) | Ledgers by the model | Statistics | Most resident memory | What is left for everything else | Allocated in the whole run | Reference, most resident memory |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | --- | ---: |
| 1 | 1 ms | 60,006 (60,001) | 2,841 kB | 155 kB | 5,504 kB | 2,508 kB | 1,068 allocations, 3,147,286 bytes | 7,680 kB |
| 8 | 1 ms | 60,041 (60,001) | 22,728 kB | 566 kB | 26,112 kB | 2,818 kB | 8,076 allocations, 24,241,942 bytes | 38,784 kB |
| 100 | 10 ms | 6,008 (6,001) | 28,800 kB | 6,658 kB | 38,656 kB | 3,198 kB | 15,427 allocations, 37,789,710 bytes | 118,416 kB |

- The ledgers held a few calls more than the model's figure for a client in step, as they must
  when a wake-up is a little late, and far fewer than the worst case (180,007 and 18,007), which
  needs stalls at the worst moments. The worst case is reached in a test on the simulated host and
  not in these runs.
- "Ledgers by the model" is the chunks that the most seats need, at 3 KiB, and the table that names
  them: 939 chunks and 1,024 places for an endpoint in the first two rows, 95 and 128 in the third.
- "What is left" is the resident memory less those two. It is the program, the C library, three
  threads and the buffers, and it agrees with the 2.5 to 4 MiB that the next section gives for them.
- A ledger that grows copies no call, so the whole run allocates little more than the ledgers and
  the statistics hold at once. With the ring of phase A1 it was twice that.
- The reference keeps the same calls in a map and used 1.4 to 3.1 times the memory in these runs.
  That is an observation about these three runs and not a claim about the programs.

## What this does not cover

- **The whole process.** The model is of the parts above. The program itself, the C library and
  the stacks of three threads come to some 2.5 to 4 MiB beside them. A kernel with transparent
  huge pages set to `always` may back a thread's stack with one page of 2 MiB, or not, from one
  run to the next.
- **The kernel's memory for the sockets**: two sockets an endpoint at the most, three with an
  export while its file handle is fetched, with the system's own buffer sizes.
- **The allocator.** Freed chunks go back to the C library, which may keep them for the process.
  Whether the resident memory goes down again after a silent server answers was not measured.
- **Fetching the file handle.** An endpoint keeps the export's path, the credential and a
  buffer for the reply until it has the handle: a few kilobytes that are then given back.
- **What the display of phase C keeps.**
