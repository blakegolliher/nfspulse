# 0021. One search for reserved source ports, shared by all endpoints

State: **Accepted** (phase B1).

## Problem

With `--reserved-port` the RPC connections leave from a port below 1024. The kernel does not
pick such a port by itself, so candidates are bound one by one until one is free. Two rules
bound the search. A connection must not leave from the port of the one before it to the same
server, which may still hold its end of the old connection. And each try is a system call in
the thread that sends the probes.

## Relevant Rust implementation

`src/connection.rs` keeps the last port for each endpoint and searches downwards from it,
from 1023 to 512 and round again. Each endpoint has a thread, so a long search delays that
endpoint only.

## Blood-native alternatives

1. **The reference's search, for each endpoint.** When 256 endpoints reconnect together each
   begins near the top, and the last of them tries some 255 ports that the others have just
   taken: about 32,000 calls to `bind` in all, in the one thread that also sends.
2. **A table of the ports in use** by this process. It cannot know the ports of other
   processes, so it needs the tries as well.
3. **One search for all**, which goes on where the last one stopped.

## Selected approach

Alternative 3: `Ports` in `src/connection.blood`. It holds the port to try next, whoever tried
the last one. The port that an endpoint used before is passed over, and is taken only when
every other port is taken. A turn of the reactor makes at most 32 tries over all endpoints
(`TRIES_PER_TURN`); a search that needs more says `NotYet` and goes on in the next turn.

After 512 tries in a row without a free port the attempt fails with the reference's message,
and the next one starts from nothing known.

The port mapper is asked from an ordinary port. It answers anyone. MOUNT and NFS connections
leave from a reserved one.

## Reasoning

Ports are given out in turn, so the next in line is nearly always free and a search ends at
its first try. The bound on a turn holds in the remaining cases, where another program holds a
block of ports.

## Tradeoffs

The ports of a run differ from those the reference would have chosen. Nothing depends on
which port it is, only on its being below 1024.

## Evidence

`connection_tests.blood` (order, wrap, the
port to avoid, the last resort, the bound on a turn, a system that denies the port) and
`export_tests.blood` (the ports of a run, in order). The results are in
[validation-b1.md](../validation-b1.md).

## Known limitations

At most 512 connections can leave from such ports at a time, fetches included. A run with more
endpoints than that, or beside other programs that use them, tells the endpoints that go
without. The reference has the same limit.

The handshake probe does not use a reserved port, here as in the reference.

## Conditions to revisit

A server that accepts only ports outside 512 to 1023, or a measurement in which the tries show
in the lateness of the sends.
