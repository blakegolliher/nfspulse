# 0016. A failure of the probing loop is told as one, and ends the run

State: accepted by the implementer in phase A2. Replaces what phase A1 did when the poller
failed.

## Problem

The one thread that probes depends on one poller. In phase A1 a poller that failed made the
reactor give up every connection and go on by the clock alone, so that every slot still got a
sample: a lost one. That reports a hundred dead servers when it is the monitor that has died,
which is the worst thing a monitor can say. And two faults of the loop itself, a turn with
work ahead and no moment to wait for, and a loop that turns without getting anywhere, ended
in a contract failure with a backtrace or not at all.

## Relevant Rust implementation

Each prober thread waits on its own socket. A failed `poll` is an error of that endpoint's
connection, a panic in any thread ends the process, and there is no loop common to all.

## Blood-native alternatives

1. Keep probing blind and mark the samples. It needs a new outcome in every output, and a
   user who does not know it reads it as a loss.
2. Open a new poller and register every socket again. It hides a fault that has no known
   cause, and may fail in the same way for ever.
3. **A typed failure** that `Reactor.turn` declares in its signature, which the run must
   handle, and which ends it with a status of its own.

## Selected approach

Alternative 3. `Reactor.turn` is `fails { nfspulse.reactor.Failure }`:

| Failure | When |
| --- | --- |
| `NoPoller { cause }` | The poller could not be opened. Nothing was probed |
| `CannotWait { cause }` | A wait failed. An interrupted wait is not a failure |
| `NothingToWaitFor` | An endpoint has work ahead, and none names a moment at which it is due |
| `NoProgress { turns }` | 1,024 turns in a row in which the loop did nothing, heard nothing and did not wait until the moment it was to wait for |

The run then stops. What had its outcome is in the summary, which is printed, and the
sentences on standard error say that the monitor failed, why, and that the remaining probes
were not measured and are not counted as lost. The exit status is **3**, which nothing else
uses. Sockets and threads are closed in the same way as at any other end.

**What counts as progress.** A turn is idle unless it worked (sent, gave up, connected, took a
slot), heard something from a socket, or had a wait with time in it that either lasted until
its moment or was cut short by a signal. 1,024 is far above what a correct loop does (the most
in any run so far is 1) and is passed in milliseconds by a loop that spins.

A wait that comes back early, with no event and no signal, is counted apart (`waits_early`)
and its turn is idle. This was missing at first. The first version took any wait with time in
it for progress, so a poller that returned at once, every time, would have spun the loop on a
whole processor for as long as the run lasted. The test for it was written first and failed.

## Reasoning

A monitor has to be able to say "I do not know". The reactor's own faults are values like
every other failure in the program, so the compiler makes the caller decide, and the run ends
with a sentence and a status a script can test for instead of a backtrace.

## Tradeoffs

- A passing fault of the poller ends the run where a retry might have saved it. No such fault
  is known on Linux for a descriptor that is open.
- One more clock reading after every wait that brings nothing.
- The reference has no status 3 (see [compatibility.md](../compatibility.md)).

## Evidence

`src/reactor_a2_tests.blood`: 2,000 interrupted waits in a row are not a failure and delay
nothing; a poller that returns at once every time ends the run after 1,024 turns, before the
clock has moved; early returns with work in between are forgiven; events for nobody, and events
for a live connection that has nothing to read, without end, each come to the same failure; a
wait that fails comes out as it is; `NothingToWaitFor` is raised without waiting. The last
cannot be reached through the public interface and is tested by taking the moment away between
the two halves of a turn. `src/headless_tests.blood`: the summary, the sentences and status 3.

## Known limitations

- Contracts (`requires`) remain on things that only a fault in the source can break, such as an
  index. They still end the program with a trap, without a summary.
- A descriptor that is reported ready for ever with nothing to read takes 1,024 turns to be
  noticed, and ends the run of every endpoint.

## Conditions to revisit

If a poller failure is ever seen in the field: then there is a cause to design for.
