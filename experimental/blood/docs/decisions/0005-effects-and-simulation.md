# 0005. The clock, the network and the poller as services; tests on the simulated host

State: accepted.

## Problem

Nearly everything that matters in nfspulse is a statement about time: a probe is sent at its
slot, lost at its deadline, late after a millisecond. Tests of such statements against real
time are slow, and they are either loose (tolerances wide enough for a busy machine) or
flaky. The brief asks that time-sensitive logic be testable deterministically, with no real
network and no sleeping, and that no abstraction be added only to show off effects.

## Relevant Rust implementation

The prober calls `Instant::now()`, the socket and `poll` directly. Its tests
(`tests/end_to_end.rs`, 36 tests) run it against a fake server on loopback in real time,
with delays of tens of milliseconds and tolerances to match. Pure parts (the timetable,
statistics) are unit tested.

## Blood-native alternatives

1. Call the operating system directly and test as the reference does.
2. Pass a clock and a transport as parameters or trait objects.
3. Declare the standard services in the signature
   (`needs { std.sys.Clock, std.sys.Net, std.sys.Poll }`) and let tests provide the
   standard library's simulated host (`std.sim`).
4. Define services of our own for "the probe transport" and "the event sink".

## Selected approach

Alternative 3. The probe loop needs the three standard services and nothing else.
`headless.run` also needs `std.sys.Dns`, `std.sys.Process` and `std.sys.Stdio`.

In tests, one composite layer provides the simulated clock, network and poller:

```blood
priv layer World = { std.sim.SimTapeStore, std.sim.SimClockStore, std.sim.SimNetStore, std.sim.NetEnv }
```

A test makes a connected pair of simulated sockets, plays the server's side by writing
replies ahead of time, each with the network delay that makes it arrive at a chosen
nanosecond, and then runs the real `probe`. Time moves only when the loop waits. A second
small layer, `Stall`, wraps the poller to make one wait return late, which is how a client
that gets no CPU looks from inside.

No service of our own was defined.

## Reasoning

The standard services are exactly the boundary the loop has with the world, and the standard
library already ships a deterministic substitute for each. So the loop that is tested is,
line for line, the loop that ships; there is no test double of our own to keep faithful. An
own "transport" service would have added a layer between the loop and the socket whose only
user is the test.

What this buys is exactness. `prober_tests.blood` states latencies as equalities
(`latency_ns: 3 * MS`), puts a reply one nanosecond after its deadline and expects a loss,
puts one exactly at the deadline and expects an answer, and runs 300 random schedules
against an independent calculation of every outcome, in about four seconds.

## Tradeoffs

- The simulated clock stands still while code runs. The tests cannot show that `sent_ns` is
  read immediately before the write and `received_ns` immediately after the read; they would
  pass with the readings a few statements away. That placement is guarded by code review and
  by the comparison with the reference on a real socket (0010).
- Replies are scripted ahead of time. A server that reacts to what it receives (needed to
  test reconnecting) is not yet built.
- Tests on the simulated host run as native code only, so they cannot use the property
  runner's tape and shrinking. The random scripts use a small generator of their own, and a
  failure names the seed and the slot.

## Evidence

`experiments/sim_tests.blood` (three tests) established that the substitution works before
the product used it. `prober_tests.blood`: 41 tests. `headless_tests.blood` runs two whole
counted runs on the simulated network, with a simulated name table and captured output. The
mutation check plants 32 defects in the loop; the validation records say how each is caught.
(Those are the figures of milestone 1. Since phase A1 the loop is a reactor with its own
tests on the same simulated host, `reactor_tests.blood`, and the mutation check plants 74
defects in the engine: [0008](0008-concurrency-model.md).)

Phase A0 added test layers that wrap a simulated service to make it behave like a real host
under pressure, each a dozen lines in `prober_tests.blood`:

| Layer | What it does | What it showed |
| --- | --- | --- |
| `Stall`, `TwoStalls`, `SleepStall` | a wait or sleep comes back late | late sends, probes too far behind to send, the size of the ring |
| `SlowSocket` | a write and a read take time | where the clock is read: before the write, after the read |
| `RefusedWrite` | one write is taken in part, not at all, or fails | partial writes and a full send buffer |
| `StalledWrite` | the client is held up between two writes of one turn | the largest the ring can get: on the plain simulated host time passes only while the loop waits, and a bound derived there was too small |
| `TimeoutFirst` | the poller reports a timeout although a reply has arrived | the other outcome of a reply at its deadline |
| `nfspulse.watch` | counts waits that do not move the clock | a loop that spins fails its test; see [0013](0013-liveness-watchdog.md) |

What a real kernel does in the cases these layers imitate was checked once on a real socket,
in `experiments/sendfull.blood`.

## Known limitations

Simulated addresses are IPv4. The simulation's own fault injection (resets, short reads,
partitions) is not yet used: it draws from the test's random tape, and the tests so far
wanted one chosen fault at one chosen moment, which a wrapping layer gives. The
fault-injection tests of phase A2 are the place for the random kind.

The layers above say what the simulated host does. Whether the real host does the same is a
separate question for each, answered by an experiment or by the comparison with the
reference on real sockets, not by these tests.

## Conditions to revisit

When milestone 2 needs a reactive server in the simulation; or if a later toolchain changes
`std.sim`, which is younger and less documented than the rest of the standard library.
