# 0017. Handshakes are made in the same reactor, by a state machine of their own

State: accepted by the implementer in phase A2.

## Problem

Once a second the product opens a new TCP connection to each endpoint and times it. That is
the network layer of its report. It must not delay an RPC probe, it must not be confused with
the RPC connection, and with many endpoints there are many at once.

## Relevant Rust implementation

`src/handshake.rs`: a thread for each endpoint that blocks in `connect_timeout`. One attempt a
second, its first at the middle of the endpoint's part of the stagger. The time allowed is the
probe timeout and at most 900 ms, so that an attempt ends before the next begins. Connected in
time is an answer; refused is an error reply, since something at the address did answer;
everything else is lost. An attempt that would start further behind than the timeout is not
made, and is lost and late. The socket is closed at once.

## Blood-native alternatives

1. A thread for each endpoint, as the reference.
2. One thread for all handshakes, with a poller of its own.
3. **A second state machine in the one reactor**, beside each endpoint.

## Selected approach

Alternative 3, `nfspulse.handshake.Shaker`. It has its own timetable, its own socket and its
own counters, and shares nothing with the endpoint but the address. An attempt is
`connect_start`; the socket is registered for writing, and its end is read by `connect_finish`
when the poller reports it. At most one attempt is under way for an endpoint. A turn takes at
most 64 handshake slots of one endpoint.

**Whose event is it.** Both kinds of sockets are in one poller. A token is the endpoint's
index, one bit for the purpose, and a generation of 31 bits that goes up when that socket is
closed. An event whose generation is not the current one is dropped and counted, so a
descriptor number that the kernel gives out again cannot carry an old event to a new socket,
and an RPC event can never end a handshake.

**Latency** runs from just before `connect_start` to the clock reading taken right after the
wait that reported the socket. A handshake finished exactly at the time allowed counts; a
nanosecond later it is lost.

**What the socket is not.** It carries no data, so it gets no `TCP_USER_TIMEOUT`, and a failed
handshake says nothing to the RPC connection and nothing on standard error: it is in the
summary, as in the reference.

## Reasoning

`connect_start` and `connect_finish` do in one thread what the reference needs a thread an
endpoint for. Everything that was built and tested for the RPC connections (bounded steps,
tokens with generations, the simulated network) serves again.

## Tradeoffs

The end of a handshake is noticed when the loop gets to it. If a turn is long, the latency
includes the wait. The reference has the same with its thread's wake-up, and both programs
take the time of their own delay into the figure.

## Evidence

16 tests in `src/reactor_a2_tests.blood`, among them the cadence and the latency to the
nanosecond, refused, silent and slow servers, the boundary at the time allowed, events for
handshakes that are gone and not yet begun, events of the one purpose under the other's state,
socket numbers used again under both, 256 endpoints with 400 ms handshakes side by side, and a
stop of 300 seconds. Against the reference: `scripts/measure-reactor.py` compares the number
of handshakes and what each server saw.

## Known limitations

- A report of the poller for the current generation is trusted to be the end of the attempt.
  Linux does not report a connecting socket as writable before it is connected or has failed.
- On loopback a connection is often made within the call itself. Its latency is then the
  call's.

## Conditions to revisit

If a processor profile ever shows connecting and closing to be a cost at many endpoints.
