# Validation record: phase A0

Phase A0 prepares the code of milestone 1 for its independent review. It adds no feature. It
takes the eight questions the review was going to ask, answers each from the code, from the
reference and from new tests, and records what was found. This document is that record, with
the exact commands and what they printed.

- Date: 2026-12-31.
- Starts from commit `20f5c14b9962986feea9c928c9f1216d10f107b0` (milestones 0 and 1). The
  branch, the commit and a clean working tree were checked before any change; nothing
  unexpected was found.
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1),
  unchanged.
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs.
- **The machine was not idle.** One of the two CPUs was fully used throughout by an unrelated
  long-running process that was not ours to stop. Every timing figure below was measured
  under that load, for both programs alike. None of them is performance evidence.

Commands are run from `experimental/blood/` unless a line says otherwise. The whole output of
each step is kept in `build/validation/` (not in git).

## What was found, in short

| | Question | Finding |
| --- | --- | --- |
| 1 | Reply and deadline ordering | No defect. Both outcomes of a reply at its deadline are now tested |
| 2 | Shared receive timestamps | No defect. **Untested before**: no test could tell where the clock was read |
| 3 | XID wrap-around | No defect. Three more cases tested |
| 4 | Ledger capacity and collisions | No collision is possible. **The documented bound was wrong**: the ring can hold four timeouts' worth of calls, not one |
| 5 | Partial writes | Handled as in the reference. **Untested before**, in the tests and on a real socket |
| 6 | Fragmented RPC records | No defect. Bounded buffering is now tested |
| 7 | The changed comparison checks | **The change had cost sensitivity**: a timetable that slips once went unseen. Repaired, and the checks now have a test of their own |
| 8 | The mutation that hung | Replaced by a liveness watchdog. A run that hangs now fails the mutation check |
| 9 | Found while answering 1 to 8 | **A defect in the accounting of late sends**, in the program. Fixed, test first |

Three of the nine are admissions about milestone 1: a wrong figure in its documents (4), a
check that was loosened further than its author knew (7), and a wrong outcome in the program
(9). Two more are paths that worked and that no test reached (2, 5).

One is an admission about this phase. Its first answer to question 4 was wrong too, and
stood for most of the phase with tests that agreed with it. Section 4 says how it was found.

What changed in the program itself (`src/` without the tests): the fix of finding 9 in
`prober.blood` (10 lines added, 6 removed, half of them comment), and two comments in
`flights.blood`. Everything else is tests, scripts, one experiment and documents.

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | passed; `build/nfspulse --version` prints `nfspulse 0.1.1` |
| Blood tests | `scripts/test.sh` | 186 of 186 passed, run afresh; 9 property tests on 200 more seeds passed; 186 of 186 passed as an optimized build |
| Reference build | `scripts/build-reference.sh` | passed; `nfspulse 0.1.1` |
| Rust baseline tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 425 unit tests and 36 end-to-end tests passed |
| Protocol vectors current | `scripts/check-reference-vectors.sh` | `src/reference_vectors_tests.blood is current` |
| The ledger's size limit, by exhaustive search | `scripts/ring-bound-search.py` | 7 of 7 small settings gave the expected figure |
| Command-line comparison | `scripts/compare-cli.py` | 36 command lines: 33 the same, 3 known differences, 0 failures |
| Self-test of the timing checks | `scripts/compare-probe.py --self-test` | 13 of 13 made-up cases judged as they should be |
| Probe comparison | `scripts/compare-probe.py --runs 3` | two runs of the command on the final script. First: 465 checks, **1 failed, for the reference**. Second: 465 checks, 0 failed. See section 7 |
| Mutation check | `scripts/mutation-check.py` | 106 planted defects: 106 caught by a failing test, 0 survived, 0 hung |
| Experiments | `blood check`, `blood test` in `experiments/`; `blood test` in `experiments/term/` | 11 of 11 and 1 of 1 passed |
| The Rust project is unchanged | `git diff --stat 49cb3c1 -- . ':!experimental/blood'` (from the repository root) | no output |

All of it except the mutation check is one command, `scripts/validate.sh`. On the final
sources and comparison script it was run twice: once with one failed check in the probe
comparison, and once with every step passed. The search of the ledger's size limit was added
to it between the two. The mutation check was run once on the final sources, after a first
complete run that is described below.

```
$ scripts/test.sh
ok: check
ok listed=0 picked=186 executed=186 passed=186 failed=0 skipped=0 refused=0     # blood test
ok listed=0 picked=9 executed=9 passed=9 failed=0 skipped=177 refused=0         # blood test --seeds 1000:200
ok listed=0 picked=186 executed=186 passed=186 failed=0 skipped=0 refused=0     # blood test --release
```

Tests by file, with milestone 1's count in brackets where it changed: `xdr_tests` 17,
`rpc_tests` 41 (39), `reference_vectors_tests` 19 (439 vectors), `nfs3_tests` 5,
`schedule_tests` 9, `flights_tests` 20 (12), `prober_tests` 41 (25), `options_tests` 13,
`summary_tests` 11, `headless_tests` 10: 186, against 160. No test was removed and none was
weakened. Three things about existing tests changed, none of them what is asserted:
`check_script` no longer provides its own simulated world, because a world with the watchdog
in it has to be provided by the test itself; the model of a loop turn in `flights_tests`
gained a way to be held up between its clock reading and its writes; and one property test
was renamed to say which stalls it covers, when a second one was added for the others.

## 1. Reply and deadline ordering

**Question.** A reply and the deadline of its probe fall close together. Does the outcome
depend on which the loop notices first, and is it the reference's outcome?

**How both programs work.** One turn of the loop, in the reference and here: send what is
due; give up every call whose deadline has come (`now >= deadline`); stop if nothing is
left; wait for the socket until the next slot or the next deadline, whichever is first; read.
A reply that is read counts unless the clock reading after the read is past the deadline
(`received > deadline`). That last test is what makes the order not matter for a late reply:
whether the loop reads it first or expires the probe first, the probe is lost.

**The one case where order decides.** A reply that is read at the very nanosecond of the
deadline counts, if it is read before the deadline is looked at. If the poller returns at
that nanosecond with a timeout and no readiness, the probe is given up first, and the reply
then answers nothing. Both outcomes are legitimate, both exist in the reference for the same
reason, and a real clock makes the case one in many millions. Milestone 1 tested the first
outcome. The second is now tested too, with a poller that reports the timeout first.

**Tests** (`prober_tests.blood`; new ones in bold):

- "a reply one nanosecond after the deadline does not change the loss"
- "a reply that is read at the deadline exactly still counts"
- **"a reply at the deadline exactly is lost if the poller reports the timeout first"**
- **"one read returns a reply that is past its deadline and one that is not: only the second
  counts"**
- **"a refusal that is read after the deadline is a loss, not an error reply"**: the deadline
  is tested before the reply is looked at, as in the reference.
- **"a reply whose read ends after the deadline is a loss, though it arrived before"**

**Planted defects, new:** "a late refusal is an error reply"; "overdue calls are given up
before the due probes are sent" (the order of the first two steps of a turn, which decides
the order of the outcomes after a stall).

**Left as it is, and worth the reviewer's eye.** The last test in the list states a rule
that is the reference's and that one may dislike: a reply that reached the socket in time
and that a stalled client reads too late is reported as lost. The loss is then the client's
doing and is charged to the server. A kernel receive timestamp would separate the two; it
would also change what the number means, and that is not for this implementation to do.

## 2. Shared receive timestamps

**Question.** One read can complete several replies. They share one clock reading. Is that
right, is it the reference's behaviour, and is it tested?

**Finding.** It is the reference's behaviour exactly: one reading after the read, used for
every record the read completed, before any decoding. The reading before the write is taken
once for each call. So a latency runs from just before the call's write to just after the
read that completed its reply, and the order of replies inside a read cannot matter.

**It was not tested.** On the simulated host a write and a read take no time and the clock
stands still between them, so milestone 1's tests passed wherever the clock was read: before
the write or after, before the read or after, once a read or once a reply. Milestone 1 said
so itself, as a limit of its tests. Three test layers now remove the limit:

- `SlowSocket` makes each write and each read take a chosen time. **"a latency includes the
  time the write and the read take"**: a reply after 5 ms, a read that takes 0.2 ms, and the
  latency must be 5.2 ms exactly.
- A stepping clock (`std.sim.ClockCtrl.set_step`) advances at every reading, so two readings
  are never equal. **"the order of two replies within one read changes neither latency"**
  runs the same exchange twice with the two replies in either order, and each probe must
  get the same latency both times.

**Planted defects, new:** "the latency starts after the write"; "the latency ends before the
read"; "each reply gets a clock reading of its own". Each is caught by these tests and by
nothing that existed before.

**Whether the real program reads the clock at those places** is shown by the tests only for
the code as compiled for the simulated host, which is the same code. The comparison with
the reference on real sockets is the second witness: the middle latency of the two programs
differs by less than 0.3 ms in every scenario.

## 3. XID wrap-around

**Question.** Identifiers count up from a random start and wrap at 2^32. Does anything
break at the wrap?

**Finding.** No. A call's seat is `xid.wrapping_sub(oldest_xid)`, and a reply is accepted
only if that distance is smaller than the number of seats in use. The subtraction wraps as
the numbering does, so the wrap is no special case. Milestone 1 tested calls in flight on
both sides of the wrap, at the ledger and through the loop.

**Added:**

- **"a reply for a call that left before the identifiers wrapped answers nothing after the
  wrap"** (`flights_tests`)
- **"a reply for a call that is not sent yet answers nothing, on either side of the wrap"**
- **"the ring grows while its calls span the wrap of the identifiers, and keeps them all"**:
  growth moves every call to a new seat, and must do so across the wrap.
- **"a probe given up before the identifiers wrap stays lost when its reply comes after the
  wrap"** (`prober_tests`, through the whole loop)

**A limit that is the protocol's.** An identifier names a call among the last 2^32 of its
connection. A reply delayed by that many calls (50 days at one call a millisecond) would be
taken for a newer call with the same identifier. The reference has the same limit, and so
does every ONC RPC client.

**For phase A2, not a defect today.** The reference numbers the calls of an endpoint in one
sequence across reconnects. Here the ledger owns the numbering of its connection. With
reconnecting, the new ledger has to start where the old one stopped, so that a reply left
over from the old connection's numbering cannot match a call of the new one. It is on the
list for A2.

## 4. Ledger capacity and collisions

**Question.** How large can the ring of calls in flight get, and can two calls ever claim
one seat?

**Collisions.** None are possible. The ring doubles before a call is launched into a full
one, every call in the open range has a seat of its own, and a reply is matched only within
that range. A repeated reply finds its seat already empty.

**Capacity: milestone 1 was wrong, and so was the first correction.** Milestone 1's comment
and decision record said the ring holds no more than the calls sent within one timeout. That
is the steady state only. With W the timeout, I the interval and q = W / I in whole numbers:

| When | Calls in the ring, at most | Defaults (2 s, 100 ms) | Extremes (60 s, 1 ms) |
| --- | --- | --- | --- |
| The loop keeps up | `q + 1` | 21, in 32 seats | 60,001, in 65,536 seats |
| The client is held up while the loop waits | `3q + 3` | 63, in 64 seats | 180,003, in 262,144 seats |
| The client is held up anywhere, also between two writes of a turn | `4q + 4` | 84, in 128 seats | 240,004, in 262,144 seats |

- The loop sends what is due before it gives up what is overdue. That order is the
  reference's, and it decides the order in which outcomes are reported. So after a stall,
  the calls that came due during it are written while the overdue ones are still seated.
- A call is not sent if its slot is more than W behind the turn's clock reading, so one turn
  writes at most `q + 1` calls.
- If every call is written at its turn's clock reading, what is seated when a turn begins
  was written within the last W, for slots within the last 2W: with this turn's own, `3q + 3`.
  It takes two stalls in a row to get there.
- On a real host the client can also be held up between the clock reading of a turn and a
  write. Those calls stay seated for W from the write, though their slots are older than
  that by the length of the stall, and a fourth timeout's worth fits: `4q + 4`. It takes
  three stalls, one of them in the middle of a turn. The argument that nothing puts more is
  in `flights_tests.blood`, above `most_in_use`.

This phase first wrote down `3q + 3` as the bound, with tests that agreed, because the model
in those tests and the simulated host both let time pass only while the loop waits. The
second look came from writing the argument out for the review: the step "a call is sent at
most W after its slot" is about the clock reading, not the write. The test that then ran the
case through the real loop passed at the first attempt, which is to say the ring did grow
past the size the first correction allowed.

The ring stays bounded, the seats at the extreme settings are the same 262,144 (on the order
of 10 MB for one endpoint), and the program was never wrong; its documents were, twice.
`flights.blood`'s head comment and [decisions/0007](decisions/0007-flight-ledger.md) are
corrected. The reference's queue has the same bounds, as it does the same things in the same
order.

**Tests:**

- **"two stalls in a row put three timeouts' worth of calls in the ring, and no more"**: the
  worst case for stalls between turns, by hand, on a model of the loop's turn.
- **"a stall between the clock reading of a turn and its writes lets a fourth timeout's
  worth of calls into the ring"**: the worst case for stalls anywhere, by hand.
- **"a steady loop against a silent server keeps one timeout's worth of calls in the ring"**
- **"the ring never holds more than three timeouts' worth of calls while the client is held
  up between turns only, whatever the replies"** and **"the ring never holds more than four
  timeouts' worth of calls, wherever the client is held up and whatever the replies"**: two
  property tests, random stalls and random replies against each formula (8 seeds by default;
  `scripts/test.sh` adds seeds 1000 to 1199; seeds 1000 to 1999 were run once by hand).
- **"two stalls against a silent server fill the ring with three timeouts' worth of calls,
  each lost once"** (`prober_tests`): the real loop on the simulated host, stalled twice
  while it waits. The test then looks at the ring: it has grown to 64 seats from 32, it is
  empty, and each of the 37 probes was reported once, lost, with the right late-send flag.
- **"a client held up between the writes of one turn fills the ring with a fourth timeout's
  worth of calls, each lost once"** (`prober_tests`): the real loop, at the proportion of
  the default settings, held up three times while it waits and once between two writes. 79
  calls are seated at one moment; the ring has 128 seats afterwards, where 64 hold three
  timeouts' worth; each of the 80 probes was reported once.

**An exhaustive search, because the argument had been wrong once.**
`scripts/ring-bound-search.py` models one turn of the loop in a few lines and visits every
state that any placement of stalls can reach, with the client held up before any clock
reading for any time up to two timeouts and an interval:

```
$ scripts/ring-bound-search.py
ok    interval 1, timeout 1: at most 6 calls in the ring over 46 states; expected 6; 3q + 3 is 6, 4q + 4 is 8
ok    interval 1, timeout 2: at most 10 calls in the ring over 406 states; expected 10; 3q + 3 is 9, 4q + 4 is 12
ok    interval 2, timeout 2: at most 6 calls in the ring over 266 states; expected 6; 3q + 3 is 6, 4q + 4 is 8
ok    interval 2, timeout 3: at most 7 calls in the ring over 1029 states; expected 7; 3q + 3 is 6, 4q + 4 is 8
ok    interval 3, timeout 4: at most 7 calls in the ring over 2667 states; expected 7; 3q + 3 is 6, 4q + 4 is 8
ok    interval 1, timeout 3: at most 14 calls in the ring over 3549 states; expected 14; 3q + 3 is 12, 4q + 4 is 16
ok    interval 3, timeout 5: at most 8 calls in the ring over 8001 states; expected 8; 3q + 3 is 6, 4q + 4 is 8
```

The figure it expects, and finds each time, is `2q + 2 + ceil(2W / I)`: the argument's three
terms without the rounding up to `4q + 4`. So `4q + 4` is never exceeded, it is reached
(interval 3, timeout 5), and `3q + 3` is exceeded in five of the seven. The search covers
small settings only, since it visits every state; three larger ones were stopped after 150
seconds without finding more than the formula allows, which shows nothing. It is a check of
the argument on a model, and the model comes from the same reading of the loop as the
argument does. That the loop is what the model says is the business of the two tests above
that run it.

**Planted defects, new:** "the ring grows a call too late"; "the ring grows on every call".

**Not done.** The ring never shrinks. After a burst at the extreme settings an endpoint
keeps its seats until the run ends. That is bounded, and it is recorded as a limitation.
With 100 endpoints at the extreme settings it would be on the order of 1 GB, which phase A2
has to look at when it bounds the state of a run without end.

**How likely the worst case is** was not estimated. A stall of a whole timeout between two
particular instructions is rare. The bound is for the size of a buffer, and has to hold for
the rare case too.

## 5. Partial writes

**Question.** A call is written with one write on a socket that does not block. What if the
socket takes part of it, or none?

**Finding.** The program does what the reference does. A call is 44 bytes. A write that
takes fewer, or that fails with `WouldBlock`, means the send buffer is full, which means the
server has stopped reading: the connection is ended with the reference's sentence ("the send
buffer is full"), the probe being written is lost, and so is every call in flight. Any other
failure ends the connection with the system's reason. The program does not wait for room
and does not send the rest later: the first would stall the timetable, and the second would
put half a call on the stream.

**It was not tested, at all.** The simulated socket takes every write whole. A test layer,
`RefusedWrite`, now makes one chosen write fall short, take nothing, or fail:

- **"a call that the socket takes only part of ends the connection, and nothing more is
  written"**: the server must hold one whole call and 10 bytes, and no more.
- **"a socket that takes nothing of a call ends the connection as a full send buffer"**
- **"a write that fails ends the connection with the system's reason"**
- **"a call that is written late and not taken is lost and late"**

**Planted defects, new:** "part of a call is taken for the whole"; "a full send buffer is
reported as a failed write"; "a failed write is reported as a full send buffer"; "the probe
of a failed write vanishes"; "the probe of a failed write is never late"; "a failed write
does not end the connection".

**What a real kernel reports** was the other open half, since the tests only show what the
program does with what a layer tells it. `experiments/sendfull.blood` fills a real loopback
connection whose peer never reads:

```
$ cd experiments && blood run exp.sendfull.main      # three runs
after 60231 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
after 60476 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
after 60627 whole calls, a write took 16 of 44 bytes; the next write failed with "Resource temporarily unavailable" (kind: WouldBlock)
```

Both cases happen, in that order, and `std.sys.Net.send_from` hands both to the program as
they are. Some 2.6 MB of calls fit first, which is why no run against the fake server had
ever come near the case.

**One difference in wording, allowed by the owner.** For a failed write the reference prints
Rust's form, `Broken pipe (os error 32)`; this program prints `Broken pipe`
([decisions/0012](decisions/0012-owner-decisions-for-beta.md), decision 2).

## 6. Fragmented RPC records

**Question.** A record may come in any number of fragments, cut anywhere by the reads. Is
the reassembly right, and is its memory bounded?

**Finding.** No defect. Milestone 1 compared the assembler with the reference's on 89 byte
streams cut at random (part of the 439 vectors), and had tests for a mark split across
reads, fragments of one byte, a record of exactly the limit and one byte over. The limit is
the reference's: 64 KiB a record, 16 KiB a read.

**Added:**

- **"empty fragments without end make no record and are not kept"**: a server can send marks
  for fragments of no bytes for ever. They must cost nothing.
- **"what the assembler holds stays within one record and one read, however long the
  stream"**: twelve records of the largest size, in awkward fragments, read 16 KiB at a
  time. After every read the buffer holds less than a record, a mark and a read; after
  draining, less than a record and a mark.
- **"a record of no bytes ends the connection"** (`prober_tests`): a complete record too
  short to be a reply is a broken stream, as in the reference.

## 7. The changed comparison checks

**Question.** Milestone 1 changed two checks of `scripts/compare-probe.py` after they had
failed: the highest latency of a slow reply became the 90th percentile, and the time from
the first call to the last became a middle value over pairs of calls half a run apart. The
reason given was that both failed for the reference as often as for the Blood build on a
busy machine. Was anything lost?

**Yes.** The middle value over half-run pairs sees a steady drift and a client that waits
for replies. It does not see a timetable that slips once by a whole interval, unless the
slip falls in the middle half of the run: for a slip in the first or last quarter, fewer
than half of the pairs straddle it, and the middle value does not move. The check it
replaced saw such a slip anywhere. A slot silently left out is one of the defects this
project exists to exclude, so this was a real loss, and milestone 1's record did not say so.

**What was done.**

1. Two ordinary checks were added, both on statistics that one late wake-up cannot move.
   Each call's lateness is measured against its slot, with the most punctual call of the run
   as the origin. At least 85 % of the calls must be within 3 ms of their slot, and so must
   the most punctual of the first five calls and of the last five. A slip puts every later
   call a whole interval behind, so these see it wherever it is, except within the last four
   calls of a run.
2. The two original checks are back as **strict** checks, with a third (the latest call is
   within 3 ms of its slot). Without `--strict` they run and are shown as notes, counted for
   each program; with `--strict` they count. They see a slip anywhere, and they fail for a
   correct program whenever the machine held it up once.
3. **The checks have a test.** `compare-probe.py --self-test` judges thirteen made-up series
   of arrival times, and each verdict must be the expected one:

| Made-up series | Ordinary checks | Strict checks |
| --- | --- | --- |
| every call on time | hold | hold |
| one send in twenty is 2 to 9 ms late, the timetable holds | hold | fail |
| ten calls leave together after a stall of 100 ms | hold | fail |
| every interval is 0.03 ms too long | fail | fail |
| the client waits for each reply | fail | fail |
| a slot is left out a third of the way through | fail | fail |
| a slot is left out a tenth of the way through | fail | fail |
| a slot is left out five calls before the end | fail | fail |
| a slot is left out two calls before the end | **hold** | fail |
| the timetable jumps an interval ahead after ten calls | fail | fail |
| each interval counts from the send before | fail | fail |
| one call is sent 5 ms early | fail | fail |
| a call is missing | fail | fail |

The second and third rows are the behaviour that must pass: late sends and a burst after a
stall, under a timetable that holds. The row in bold is the limit that remains, on record.
With milestone 1's checks alone, the rows "a tenth of the way through", "five calls before
the end" and "jumps ahead" held as well.

**The comparison on the final script:**

`scripts/compare-probe.py --runs 3` was run twice on the final script, as part of
`scripts/validate.sh`, and both results are given because the first was not clean.

```
first:   465 checks, 1 failed
         strict checks, run as notes: reference: 17 of 51 did not hold; Blood: 20 of 51 did not hold
second:  465 checks, 0 failed
         strict checks, run as notes: reference: 18 of 51 did not hold; Blood: 19 of 51 did not hold
```

The one failure:

```
FAIL  reference 90th percentile (a slow reply): 26.378 ms, expected 25.000 to 25.825 ms
ok    Blood 90th percentile (a slow reply): 25.708 ms, expected 25.000 to 25.825 ms
```

It is the Rust reference that was outside the tolerance, in the scenario where every second
reply takes 25 ms, and in the same run its highest latency was 33.9 ms and eight of its
hundred calls arrived more than 3 ms behind their slots. The machine held it up. The check
is one of milestone 1's replacements. It was not touched and its tolerance was not widened:
it is recorded here as a check that a correct program can fail on this machine. On the final
script it ran twelve times (two commands, three runs each, two programs) and failed once.
`scripts/validate.sh` therefore failed once and passed once on the same tree. The log of the
first run is kept as `build/validation/compare-probe-first-run.log`.

The strict checks, by kind, as the number that did not hold:

| Strict check | Reference, first run | Blood, first run | Reference, second run | Blood, second run |
| --- | --- | --- | --- | --- |
| Time from the first call to the last, within 3 ms | 0 of 24 | 1 of 24 | 1 of 24 | 2 of 24 |
| The latest call within 3 ms of its slot | 14 of 24 | 16 of 24 | 14 of 24 | 14 of 24 |
| Highest latency of a slow reply within 0.825 ms of the delay | 3 of 3 | 3 of 3 | 3 of 3 | 3 of 3 |

What the new ordinary checks had to tolerate in those 96 scenario runs: the lowest share of
calls within 3 ms of their slot was 92 of 100 for the reference and 143 of 150 for the Blood
build, against the 85 % required; the latest single call was 17.9 ms behind its slot for the
reference and 18.3 ms for the Blood build, against the 40 ms that would be needed at the
very end of a run to fail the check on its last five calls.

**What this does not settle.** On this machine the strict checks fail about as often for
the reference as for the Blood build, which says the machine is the cause and says nothing
more. Whether the Blood build passes them on an idle machine is not known. Phase D2 runs
`--strict` there.

## 8. The mutation that hung

**Question.** One planted defect (a slot that comes due a nanosecond late) was "caught" by
the mutation script's time limit of 120 seconds, not by a failing test. Why did it hang, and
can a test catch it?

**Why.** It did not hang in the sense of one test that never ended. On the simulated clock a
wait of zero nanoseconds ends where it began. The defect makes the loop believe a probe is
due that is not, by a nanosecond; the loop waits zero nanoseconds for it, and again, for
ever. A test that spins so is stopped by the test runner after 30 seconds (seen for the two
whole-run tests of `headless_tests.blood`, before the watchdog). Several tests spin, one
after the other, and the suite did not end within the script's 120 seconds.

**What was done.** A watchdog, `src/watch_tests.blood`: two layers that the tests' simulated
world puts above the poller and the clock. They count waits in a row during which the
simulated clock did not move, and stop the test at 64. A correct loop makes two or three.
[decisions/0013](decisions/0013-liveness-watchdog.md) has the design and its alternatives.

With the defect planted by hand:

```
$ blood test src/prober_tests.blood      # ends after 6 s
blood trap: requires_violation in nfspulse:nfspulse.watch.the_clock_moved
```

with a backtrace through `wait_for_replies`. In the mutation check the same defect is now
caught by 41 failing tests.

**The script.** A run that does not end within its limit, or in which the runner had to stop
a test at its own limit, now gets the verdict `HUNG`. It is counted apart from "caught" and
makes the script fail. A defect has to be caught by a test.

**A limit.** The watchdog sees loops that wait. A loop that spins without waiting is left to
the runner's 30 seconds, and to `HUNG`. No planted defect does that today.

## 9. Found on the way: late sends without a connection

Answering question 1 meant reading the reference's loop again, function by function. That
turned up a difference that no question had asked about.

**The reference.** When a slot comes due and the client is further behind it than the
timeout, the probe is reported as lost and as a late send, "with or without a connection"
(`emit_too_late_to_send`): that the probe did not leave on time is the client's doing. A
probe that is due, not that far behind, and cannot be sent for want of a connection is lost
and not late (`emit_unsent`).

**Milestone 1.** After the connection was lost, and when it could not be opened at all,
every remaining probe was reported as lost and never as late. A client that was stalled for
longer than the timeout while the connection was down under-reported its late sends. The
reported losses were right.

**Fix, test first.** Two tests were written and seen to fail:

- **"without a connection, a probe that the client is too far behind to serve is lost and
  late"**
- **"after the connection is lost, a probe that the client is too far behind to serve is
  lost and late"**

```
$ blood test src/prober_tests.blood -k "too far behind to serve"      # before the fix
  fail cases=1: blood failure: assert failed in nfspulse:nfspulse.prober.after the connection is lost, a probe that the client is too far behind to serve is lost and late (src/prober_tests.blood:948)
  fail cases=1: blood failure: assert failed in nfspulse:nfspulse.prober.without a connection, a probe that the client is too far behind to serve is lost and late (src/prober_tests.blood:924)
listed=0 picked=2 executed=2 passed=0 failed=2 skipped=0 refused=0
```

Then `lose_what_is_left` in `prober.blood` was given the timeout and the reference's rule.
Both tests pass. **Planted defects:** "a probe never sent counts as late" (it existed, and
now has to tell the two cases apart) and, new, "without a connection, a probe far behind is
not late".

**Why nothing caught it.** The tests were written from the same reading of the reference as
the code. The comparison with the reference has a scenario for a lost connection and none
that also stalls the client, which it cannot do from outside. This is risk R10, come true
once.

**Still different, by design of the milestones.** The reference reconnects; this program
does not yet. After an attempt to reconnect, the reference reports the slots that came due
during the attempt as lost and not late, whatever their age (`lose_due_probes`). That rule
has nothing to apply to until phase A2 brings reconnecting, and is on its list.

## Mutation check

```
$ scripts/mutation-check.py      # the new defects, the one that used to hang, and the last line
caught     schedule: a slot is due one nanosecond late  [41 of 186 tests failed]
caught     flights: the ring grows a call too late  [6 of 186 tests failed]
caught     flights: the ring grows on every call  [8 of 186 tests failed]
caught     prober: a probe never sent counts as late  [11 of 186 tests failed]
caught     prober: without a connection, a probe far behind is not late  [2 of 186 tests failed]
caught     prober: the latency starts after the write  [1 of 186 tests failed]
caught     prober: the latency ends before the read  [2 of 186 tests failed]
caught     prober: each reply gets a clock reading of its own  [1 of 186 tests failed]
caught     prober: a late refusal is an error reply  [1 of 186 tests failed]
caught     prober: part of a call is taken for the whole  [1 of 186 tests failed]
caught     prober: a full send buffer is reported as a failed write  [2 of 186 tests failed]
caught     prober: a failed write is reported as a full send buffer  [1 of 186 tests failed]
caught     prober: the probe of a failed write vanishes  [4 of 186 tests failed]
caught     prober: the probe of a failed write is never late  [1 of 186 tests failed]
caught     prober: a failed write does not end the connection  [4 of 186 tests failed]
caught     prober: overdue calls are given up before the due probes are sent  [2 of 186 tests failed]
...
106 caught by a test, 0 refused by the compiler, 0 survived, 0 hung, 0 not planted
```

(The brackets are shortened here; the script prints the test runner's whole result line.)

106 planted defects, against 92 in milestone 1. By file: `prober` 32 (20), `rpc` 29,
`headless` 10, `flights` 9 (7), `summary` 7, `xdr` 6, `schedule` 6, `options` 4, `nfs3` 3.
Fourteen are new, and the sections above name them. Each is a way of getting wrong a rule
that phase A0 put under test, and was planted to see that the new tests fail for it.

The run above is the second complete one. The first ended with 105 caught and one "not
planted": the defect "probes after a lost connection vanish" is planted by replacing a line
of `prober.blood`, and the fix of finding 9 had changed that line. Its text in the script was
brought up to date; nothing else about it changed.

One defect was drafted and dropped before it was ever run: "a reply from before the oldest
call is taken for a call in flight", a contrived edit to arithmetic that earlier tests
already cover. No defect that survived or hung was removed or rewritten to make it fail.

## What was not run, and what is not known

- **Nothing was run on an idle machine.** Every timing figure is from a machine with one of
  its two CPUs taken. The strict timing checks are therefore reported and not relied on.
- **Nothing was sent to a real NFS server.** That is phase D3, and needs the owner's
  endpoints and authorization.
- **No kernel older than 5.14** was tried (risk R4 stands).
- **The watchdog has no test of its own**, since a test cannot expect a trap. The planted
  defect that used to hang is its test, and the mutation check runs it.
- **A partial write on a real socket** was observed by the experiment, which shows what the
  kernel reports. The whole program has not been run against a server that stops reading:
  the reference's fake server has no such behaviour, and filling 2.6 MB at 44 bytes a call
  takes 60,000 calls. The path from the report to the outcome is covered by the tests on the
  simulated host only.
- **The reviewer's own questions.** These eight were the ones the handoff of milestone 1
  named. The review may have others.

## Questions for the independent review

1. **Finding 9, the rule for late sends without a connection.** Is the reading of the
   reference right, and is the fix complete for a program that does not reconnect?
   `prober.blood`, `lose_what_is_left`; reference `src/prober.rs`, `send_due_probes`,
   `emit_too_late_to_send`, `emit_unsent`, `lose_due_probes`.
2. **The capacity argument** in `flights_tests.blood` (the comment above `most_in_use`). Is
   `4 * (W / I) + 4` a true upper bound for a client held up anywhere? The implementer got
   this wrong once in this phase, with tests that agreed, so it deserves a reading by
   someone else. An exhaustive search on seven small settings agrees with the argument
   exactly, and is only as good as its model of the loop (`scripts/ring-bound-search.py`,
   steps 1 to 4 of its head comment against `exchange` in `prober.blood`).
3. **The order of sending and expiring** within a turn. It is the reference's, and it is the
   reason the ring needs more than one timeout's worth of seats. Is keeping the reference's
   order of outcomes worth that?
4. **A reply that arrived in time and was read late is a loss** (question 1, last
   paragraph). Kept because it is the reference's rule. Is that the right call for a tool
   whose purpose is to attribute latency?
5. **The ordinary timing checks of the comparison.** Are 85 % within 3 ms, and the five
   calls at each end, the right way to be robust on a busy machine without going blind? The
   self-test shows what they see; the tolerances themselves are a judgement.
6. **The watchdog's limit of 64** waits at one instant, and its failure by trap instead of
   by assertion.
7. **Test layers that wrap a service** (`SlowSocket`, `RefusedWrite`, `StalledWrite`,
   `TwoStalls`, `SleepStall`, `TimeoutFirst`). They are new in phase A0 and carry most of its evidence.
   Does each imitate the real host faithfully enough for what its tests conclude?
