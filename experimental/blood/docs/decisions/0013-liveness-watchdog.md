# 0013. A watchdog for loops that wait on the simulated clock

State: accepted (phase A0).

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

## Known limitations

- It sees loops that wait. A loop that spins without waiting at all is left to the runner's
  time limit, and gets the verdict `HUNG` in the mutation check.
- The watchdog itself has no test: a test cannot expect a trap. The planted defect above is
  its test.
- Property tests run on the VM, where the runner does not stop a test that does not end.
  Every loop in them must have a fixed bound (`AGENTS.md`).

## Conditions to revisit

If Blood lets a layer of a shareable service report through the test's assertions, the trap
should become a failure with a sentence. If the reactor of phase A1 waits in another way
than `Poll.wait` and `Clock.sleep`, that way needs a watched layer too.
