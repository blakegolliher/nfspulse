# 0013. A watchdog for loops that wait on the simulated clock

State: accepted (phase A0). Extended in phase A1 with a watchdog for the turns of the reactor.
Since phase A2 the program has one of its own ([0016](0016-engine-failure.md)), which ends a
run that makes 1,024 turns without progress. The one described here is the tests', stops after
3, and measures from outside the reactor, so that it does not rest on what it checks.

## Problem

On the simulated clock, time moves only while the program waits, and a wait of zero
nanoseconds ends where it began. A loop that is wrong about what it is waiting for (it
believes something is due that is not yet, by a nanosecond) therefore waits again and again
at one instant and never ends.

Milestone 1 met this through its mutation check. One planted defect, a slot that comes due a
nanosecond late, made simulated runs spin. The test runner stops a native test after 30
seconds, one test at a time, so the suite with that defect did not end within the 120
seconds the mutation script allows, and the script counted "no end within 120 s" as caught.
A defect was being caught by a clock running out, with nothing to say where the loop was
stuck.

## Relevant Rust implementation

None. The reference's tests run on real time against a fake server, where such a loop spins
for a nanosecond and goes on.

## Blood-native alternatives

1. Leave it to the runner's time limit of 30 seconds a test.
2. `@budget(max_steps: N)` on each test: a trap after N steps of execution. It needs a
   number for every test, tuned to the test and not to the defect.
3. A layer that wraps the poller and the clock, which the tests provide above the simulated
   host, and that counts the waits during which the clock did not move.

## Selected approach

Alternative 3, in `src/watch_tests.blood` (namespace `nfspulse.watch`, compiled for tests
only).

- `WatchedPoll` wraps `std.sys.Poll.wait` and `WatchedClock` wraps `std.sys.Clock.sleep`.
  Each reads the simulated clock before and after the call it wraps.
- 64 waits in a row that end at the instant they began stop the test. A correct loop needs
  two or three at one instant: it reads everything that has arrived, sends what is due, and
  then waits for a later moment.
- The test worlds of `prober_tests.blood` and `headless_tests.blood` include both layers, so
  every test that runs the probe loop has the watchdog.
- The mutation script gives a run that hangs, or in which the runner had to stop a test at
  its time limit, a verdict of its own, `HUNG`, which fails the check. A defect has to be
  caught by a test that fails.

### The reactor's turns (phase A1)

A reactor with many endpoints waits many times at one simulated instant, and rightly. A
hundred endpoints whose slots fall on the same nanosecond, a backlog of a hundred thousand
overdue slots worked off 256 to the turn, a thousand replies that arrive together: each is
a long row of waits during which the clock does not move. Counting such waits cannot tell
them from a loop that is stuck, and the count of 64 would have had to be raised for every
new test. It was not raised.

The tests of the reactor (`reactor_tests.blood`) turn the reactor themselves, one turn at a
time, and ask after every turn what the turn has to show for itself (`Idleness` in
`watch_tests.blood`). A turn is idle when all of these are as they were before it:

- the simulated clock;
- the number of probes that have their outcome;
- the bytes the reactor has written to the network and read from it.

Three idle turns in a row stop the test. A turn that takes 256 overdue slots reports 256
outcomes; a turn that reads a thousand replies moves their bytes; a turn that writes four
calls for each endpoint moves theirs. One idle turn is legitimate: a wait can return for a
socket whose event is stale, and an attempt to connect can be answered at once. Two in a row
happen when such a turn follows one that found nothing due. Three do not happen in any test,
with one endpoint or a hundred, and the figure does not depend on the number of endpoints.

Two choices in this were forced by planted defects that got past a first version:

- **All three are measured outside the reactor.** The first version took "requests written
  and reads that returned bytes" from the reactor's own counters. A reactor that ignores the
  end of a stream counts every empty read as a read, and so reported progress for ever. The
  bytes are now counted by a layer around the network (`CountedNet`), which the test
  provides around the reactor alone.
- **What happens to a connection is not progress.** The first version counted every event.
  A reactor that tries to connect again at once, instead of after its wait, reports a failed
  attempt in every turn, for ever. Only the outcomes of probes count now.

A reactor can also be wrong without being stuck: one that sends every overdue call writes a
hundred thousand of them where a correct one writes none, and one that never empties its
request buffer writes megabytes. Each turn of such a run does something, so the watchdog
rightly leaves it alone, and on the simulated network it would take minutes. The helper that
turns the reactor therefore stops a run that has moved more bytes than its probes can
account for (128 for each slot, where a call is 44 and a reply 28), and a test that states
how many turns a backlog takes gives that number as a limit (`most_turns_at_once`). A run
that is stopped leaves slots without an outcome, and its test fails on that.

The tests that run the whole program (`headless_tests.blood`) and the tests of a single
connection (`prober_tests.blood`) cannot see the turns, and keep the count of 64 waits.
None of them has a backlog at one instant that comes near it. A test that needs one belongs
in `reactor_tests.blood`.

## Reasoning

It is a statement about the loop and not about one test: "the loop does not wait without
time passing". It needs no tuning, costs two clock readings a wait, and fails within seconds
with a backtrace that ends in the loop that spun.

## Tradeoffs

The failure is a trap (`requires_violation` in `the_clock_moved`) and not an assertion with
a sentence. The poller and the clock are services that parallel workers may call, and Blood
does not let a layer of such a service ask for the test's assertion service. The trap names
the watchdog's file and line, and the backtrace names the loop.

## Evidence

With the defect planted that used to hang, `prober_tests.blood` fails in 6 seconds and
`headless_tests.blood` in 5, each with a trap at `watch_tests.blood` and a backtrace through
`wait_for_replies`. In the mutation check that defect is now caught by 41 failing tests, and
no defect of the 106 has the verdict `HUNG`.

No test in the suite trips the watchdog without a planted defect.

For the turns of the reactor: `watch_tests.blood` has two tests of `Idleness` itself (what
counts as an idle turn, and that a turn which does something starts the count again). The
mutation check of phase A1 plants the defects that make a reactor turn for ever (the end of
a stream that is ignored, an attempt to connect that is repeated at once, a batch that is
said to go on when nothing is due) and the defects that make it run away (every overdue call
sent, requests that pile up in the buffer); [validation-a1.md](../validation-a1.md) has the
verdict of each. The test of a hundred thousand overdue slots makes more than 400 waits at
one instant and does not trip the watchdog.

## Known limitations

- The count of waits sees loops that wait. A loop that spins without waiting at all is left
  to the runner's time limit, and gets the verdict `HUNG` in the mutation check. The watchdog
  of the reactor's turns does not have this limit: it counts turns, whatever they do.
- The limits on bytes and on turns at one instant are bounds on what a correct run does,
  with room to spare. They stop a run that has run away; they are not what finds the defect.
- The watchdog itself has no test: a test cannot expect a trap. The planted defect above is
  its test.
- Property tests run on the VM, where the runner does not stop a test that does not end.
  Every loop in them must have a fixed bound (`AGENTS.md`).

## Conditions to revisit

If Blood lets a layer of a shareable service report through the test's assertions, the trap
should become a failure with a sentence. If the reactor comes to wait in another way than
`Poll.wait` and `Clock.sleep`, that way needs a watched layer too. If a test of the whole
program needs a long backlog at one instant, the program needs a way to let a test see its
turns, and the count of 64 is not to be raised for it.
