# 0020. The file handle is fetched beside the probes, by a state machine of the endpoint

State: **Accepted** (phase B1).

## Problem

A GETATTR probe asks about a file handle, and a client gets its first handle from the MOUNT
service: ask the port mapper for the service's port (unless `--mount-port` gives it), send
MNT, take the handle, send UMNT so that the client does not stay on the server's mount list.
That is up to three calls on two connections, and each may take as long as a probe may.

One reactor serves all endpoints ([0008](0008-concurrency-model.md)). It may not wait for one
server, so the conversation cannot be written as a sequence of blocking calls.

The second question is the timetable. GETATTR is a probe of its own, due at its own times, on
the connection that also carries NULL.

## Relevant Rust implementation

`src/root_handle.rs` holds the conversation with blocking calls. `src/probing.rs` runs it for
one endpoint after another before the first probe, and the thread of an endpoint that was out
of reach then repeats it as part of reconnecting. A server that answers and refuses ends the
program with status 1. A server that is out of reach costs a note, and the other endpoints are
probed.

GETATTR has a timetable shifted by half an interval against NULL, so that neither waits
behind the other at the server.

## Blood-native alternatives

1. **A task for each fetch** in a scope, with blocking calls. The code would read like the
   reference's. But a task that waits for a server cannot be cancelled, so the end of a run
   would wait for it, and the connection would have to travel between tasks.
2. **Fetch for all endpoints before the run**, as the reference does, in the calling thread.
   With 256 endpoints of which some are silent, the start of a run takes their timeouts one
   after another. And the fetch during the run needs another way all the same.
3. **A state machine** that the reactor turns, as the endpoint itself is one.

## Selected approach

Alternative 3: `Fetcher` in `src/root_handle.blood`. It has a step (port mapper, mount,
unmount) and a line (closed, connecting, calling). Its `wake_ns` is part of the endpoint's, so
the poller wakes in time for its deadlines. One turn does at most one thing for it.

The endpoint connects to the NFS port first. If that is out of reach there is nothing to ask
about, and the note is the same as without an export. With the connection made and no handle
in hand the link is `Waiting`: the socket is kept, no probe is sent, and the fetcher works.
With the handle the link is `Up`, and both timetables send on it.

The handle is encoded once, into the arguments of GETATTR, and the fetcher is dropped. It is
kept when the connection is lost: a server hands out the same handle for the same directory.

What a failure means follows the reference. `Unavailable.is_out_of_reach` separates a service
that gave no answer, where a later attempt may succeed, from one that answered and refused.
Before the first probe a refusal ends the run with status 1 and the message; during the run
it is a note, and the endpoint tries again.

The second timetable is the first one moved by half an interval
(`Timetable.half_an_interval_later`). The endpoint takes the earlier of the two next slots, so
probes leave in the order of their scheduled times also after a stall.

## Reasoning

The fetch has the same shape as everything else the reactor does: a socket, a deadline, a next
step. Written as a state machine it needs no thread, no lock and no way to cancel it beyond
closing its socket. All endpoints fetch at the same time, so a run with a silent MOUNT service
starts as fast as one without.

## Tradeoffs

The sequence is harder to read than three blocking calls. The table at the head of the file is
there for that reason.

An endpoint with an export has up to two sockets while it fetches: its own and the fetcher's.
The handshake probe has a third. The check of the descriptor limit counts three for each
endpoint of such a run.

## Evidence

`root_handle_tests.blood` takes each step and each failure on the simulated host, and
`export_tests.blood` makes whole runs beside a healthy neighbour: an endpoint without a handle
is down and its neighbour notices nothing, and one whose MOUNT service comes back comes up with
the next attempt. Eight scenarios of `scripts/compare-probe.py` run both programs against the
same fake server with an export. The results are in [validation-b1.md](../validation-b1.md).

## Known limitations

A handle that goes stale during a run (the export was replaced) is not fetched again: every
GETATTR is then an error reply, and is counted as one. The reference does the same.

One real NFS server has been asked, for some seconds at a time
([validation-b1.md](../validation-b1.md), section 3). Others may behave differently.

## Conditions to revisit

A real server that hands out handles which do not outlive a connection, or one that needs
UMNT to be left out.
