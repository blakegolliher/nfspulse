# 0008. One reactor for all endpoints

State: **proposed**. Nothing of it is built. The project owner has decided how it is to be
decided ([0012](0012-owner-decisions-for-beta.md), decision 4): phase A1 builds a narrow
reactor, measures it at 1, 8, 32 and 100 simulated endpoints, and compares it with
structured tasks if endpoints do not stay independent. This record is rewritten with those
measurements.

## Problem

The complete program probes many endpoints at once, each with an RPC connection and a
handshake probe; a name that resolves to many addresses gives one endpoint for each, and the
design should hold for a hundred or more. An endpoint that is
slow, silent or dead must not disturb the probing of another; every probe must leave on
schedule; and a failure must stay with its endpoint. The brief asks that Blood's structured
concurrency be considered, that the thread-for-each-worker design not be copied mechanically,
and that there be no unbounded queue.

## Relevant Rust implementation

Two OS threads for each endpoint (RPC prober, handshake prober), started detached and never
joined. Each owns its sockets and nothing else. One unbounded `mpsc` channel carries every
sample, link change and note to the main thread, which owns all state. A panic in any thread
ends the process, because a run that lost a thread would wait for ever. With a hundred
endpoints that is two hundred threads, each asleep nearly all the time.

Why threads: in Rust's standard library, a thread is the unit that can wait on one socket
with a deadline; and `connect_timeout` blocks, so each handshake needs a thread to block in.

## Blood-native alternatives

1. **A task for each prober** under `std.tasks` with a scope, and a channel to the owner of
   the state. The nearest to the reference. Structured: the scope joins or cancels its
   tasks, so "a prober died and nobody noticed" cannot happen.
2. **One reactor.** One loop, one `std.sys.Poll`, every RPC socket and every handshake
   socket registered in it. One wait, until the earliest due time or deadline of any
   endpoint. Each endpoint is a value (its timetable, its ledger, its assembler, its link
   state) that the loop steps when its socket is ready or its time has come. A handshake is a
   non-blocking connect (`std.sys.Net.connect_start`, then `connect_finish` when the socket
   becomes writable), so it needs no thread to block in.
3. **A few reactors**, each with a share of the endpoints, as tasks in one scope.

## Selected approach

Proposed: alternative 2, with alternative 3 as the fallback if measurement shows one thread
is not enough. Samples leave the reactor without a queue: at the end of each turn it hands
the turn's samples, as a borrowed slice, to the owner of the state, which in a single-threaded
program is simply the caller.

## Reasoning

- The prober of milestone 1 already has the shape of a reactor with one socket: non-blocking,
  one wait for both the socket and the timetable. Going to many sockets changes the wait's
  set and the search for the earliest time, not the logic of a connection.
- With one thread there is no hand-over of samples between threads, so the unbounded channel
  disappears instead of being replaced by a bounded one with a policy for when it is full.
- All state has one owner without locks, which is the property the reference built its
  channel to get.
- Signals fit the same wait (`std.sys.Signals` gives a descriptor for the poller), so does
  the terminal's input later.
- The whole reactor can run on the simulated host, many endpoints included, which a design
  with threads cannot.

## Tradeoffs

- **Independence is no longer given by the operating system.** In the reference a prober
  that computes for too long delays only itself. In a reactor it delays everyone. This holds
  only if no step blocks and every step is short, and it must be shown, not assumed.
- **One thread bounds the send rate.** A hundred endpoints at a 1 ms interval is 100,000
  sends a second. The reference spreads that over a hundred threads and as many cores as
  there are.
- A stall of the one thread (the process is stopped, the machine is overloaded) makes every
  endpoint's sends late at once. In the reference the scheduler could still run some threads.

## Evidence

So far only indirect:

- The single wait wakes on time (`experiments/timing.blood`; numbers in
  [feasibility.md](../feasibility.md)).
- Tasks, scopes, cancellation and channels work, should the fallback be needed
  (`experiments/tasks_tests.blood`), and the hand-over between tasks was measured
  (`experiments/tasks.blood`).
- A non-blocking connect and a signal descriptor exist in the standard library
  (`experiments/signals.blood` shows the latter working).

What milestone 2 must add before this is adopted: a run with a hundred endpoints at the
shortest interval, comparing late sends and send lateness with the reference on the same
machine; and a simulated run in which one endpoint stalls and another's send times are
checked to the nanosecond.

## Known limitations

Not yet measured at all at the target load. The development machine has two CPUs, which
makes it a poor place to judge the reference's two hundred threads against one.

## Conditions to revisit

If the measurement shows late sends that the reference does not have; if a step turns out
to be unavoidably slow (name resolution during a run would be, and is not planned); or if
the project owner prefers the nearest equivalent of the reference (alternative 1).
