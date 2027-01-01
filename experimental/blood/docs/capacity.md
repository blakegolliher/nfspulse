# Capacity: what a run can hold in flight

What the calls in flight cost in memory, for 1 to 256 endpoints and for the settings at the
ends of what the command line takes; what was measured; and the run that is refused. The
decision behind it is [decisions/0014](decisions/0014-resource-policy.md). The figures of the
model are functions in `src/capacity.blood`, held to this page by `src/capacity_tests.blood`.

## The model

Every endpoint has a ledger of the calls it has sent and not yet seen answered or given up.
A call in the ledger takes one seat of 48 bytes. The ledger starts with 32 seats, doubles
when it is full, and goes back to 32 when it is empty.

With `q = timeout / interval` in whole numbers:

| | Calls in one endpoint's ledger |
| --- | --- |
| The server answers | a few: those whose reply is on its way |
| The server answers nothing, the client keeps up | `q + 1`: the calls of one timeout |
| The server answers nothing and the client is held up at the worst moments | at most `3q + 3 + 4` |
| The same with a second timetable on the connection (the GETATTR probes of phase B1) | at most `6q + 6 + 4` |

The 4 is the number of calls an endpoint may write in one turn of the reactor. The last two
rows are found by a search over every placement of stalls
(`scripts/ring-bound-search.py`), and the third is reached exactly by a test that drives
the program through such stalls (`prober_tests.blood`: "the stalls that fill the ledger
most leave 3q + 3 calls and a turn's writes in it, and each call is lost once").

No probe is ever dropped to keep a ledger small. What bounds the memory is the run that is
refused: before anything is sent, the program works out the worst case for its settings
over all its endpoints, and refuses a run that could need more than 1 GiB for its ledgers.

## One timetable (NULL probes, phase A1)

"In step" is the second row above, "worst case" the third. The seats are the worst case
rounded up to a power of two, which is what the ledger would have allocated, and the bytes
follow from the seats.

| Interval | Timeout | In step | Worst case | Seats | 1 endpoint | 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 3 | 13 | 32 | 1.5 KiB | 12 KiB | 48 KiB | 150 KiB | 384 KiB | 699,050 |
| 100 ms | 2 s | 21 | 67 | 128 | 6 KiB | 48 KiB | 192 KiB | 600 KiB | 1.5 MiB | 174,762 |
| 10 ms | 2 s | 201 | 607 | 1,024 | 48 KiB | 384 KiB | 1.5 MiB | 4.7 MiB | 12 MiB | 21,845 |
| 1 ms | 2 s | 2,001 | 6,007 | 8,192 | 384 KiB | 3 MiB | 12 MiB | 38 MiB | 96 MiB | 2,730 |
| 1000 ms | 60 s | 61 | 187 | 256 | 12 KiB | 96 KiB | 384 KiB | 1.2 MiB | 3 MiB | 87,381 |
| 100 ms | 60 s | 601 | 1,807 | 2,048 | 96 KiB | 768 KiB | 3 MiB | 9.4 MiB | 24 MiB | 10,922 |
| 10 ms | 60 s | 6,001 | 18,007 | 32,768 | 1.5 MiB | 12 MiB | 48 MiB | 150 MiB | 384 MiB | 682 |
| 1 ms | 60 s | 60,001 | 180,007 | 262,144 | 12 MiB | 96 MiB | 384 MiB | 1.2 GiB (refused) | 3 GiB (refused) | 85 |

## Two timetables (NULL and GETATTR probes, from phase B1)

| Interval | Timeout | In step | Worst case | Seats | 1 endpoint | 8 | 32 | 100 | 256 | Most endpoints in 1 GiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1000 ms | 2 s | 6 | 22 | 32 | 1.5 KiB | 12 KiB | 48 KiB | 150 KiB | 384 KiB | 699,050 |
| 100 ms | 2 s | 42 | 130 | 256 | 12 KiB | 96 KiB | 384 KiB | 1.2 MiB | 3 MiB | 87,381 |
| 10 ms | 2 s | 402 | 1,210 | 2,048 | 96 KiB | 768 KiB | 3 MiB | 9.4 MiB | 24 MiB | 10,922 |
| 1 ms | 2 s | 4,002 | 12,010 | 16,384 | 768 KiB | 6 MiB | 24 MiB | 75 MiB | 192 MiB | 1,365 |
| 1000 ms | 60 s | 122 | 370 | 512 | 24 KiB | 192 KiB | 768 KiB | 2.3 MiB | 6 MiB | 43,690 |
| 100 ms | 60 s | 1,202 | 3,610 | 4,096 | 192 KiB | 1.5 MiB | 6 MiB | 19 MiB | 48 MiB | 5,461 |
| 10 ms | 60 s | 12,002 | 36,010 | 65,536 | 3 MiB | 24 MiB | 96 MiB | 300 MiB | 768 MiB | 341 |
| 1 ms | 60 s | 120,002 | 360,010 | 524,288 | 24 MiB | 192 MiB | 768 MiB | 2.3 GiB (refused) | 6 GiB (refused) | 42 |

The default settings (100 ms and 2 s) need 6 KiB for an endpoint, 12 KiB with the second
timetable. The default timeout fits 256 endpoints at every interval. The budget is reached
only where the shortest intervals meet the longest timeouts and many endpoints.

## The run that is refused

A probe every millisecond with 60 seconds to be answered, for 100 endpoints, is the first
row of the table above that does not fit. The program prints this and ends with status 1,
before it has opened a connection:

```text
nfspulse: a probe every 1 ms with 60000 ms to be answered can leave 180007 calls unanswered at an endpoint, and keeping track of them for 100 endpoints could take 1200 MiB, above the limit of 1024 MiB; give a longer --interval or a shorter --timeout, or at most 85 endpoints
```

With 85 endpoints the same settings run. The reference has no such limit: it would start
the run and grow with it. This is a difference from the reference that the owner has not
yet been asked about; [decisions/0014](decisions/0014-resource-policy.md) gives the reasons
and [compatibility.md](compatibility.md) lists it.

## What was measured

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

- The ledger is the only part of an endpoint that grows with the settings. The rest is
  fixed: a read buffer that takes at most 16 KiB at a time, a buffer for the request being
  written, and the assembler of one record. The measured runs include all of it.
- The statistics that phase B2 adds (histograms, windows for the display) are bounded by
  their own sizes and not by the calls in flight. They get their own figures then.
- The temporary limit of 8,000,000 probes in a counted run is about the samples a run keeps
  until its summary, and goes away with the statistics of phase B2.
