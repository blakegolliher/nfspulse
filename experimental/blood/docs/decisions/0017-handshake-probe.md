# 0017. Handshakes are made in the same reactor, by a state machine of their own

State: accepted by the implementer in phase A2. The review of phase A2 kept the design and
asked for at most one attempt in a turn and for a second look at the end of the time allowed;
both are in since phase A2.1.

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
when the poller reports it. At most one attempt is under way for an endpoint.

**Two budgets for a turn.** In one turn of the reactor an endpoint may account for 64 handshake
slots that have grown too old to be made, and it may make **one** attempt. The first costs a
comparison and an event. The second costs three system calls or more, and on a loopback or a
refusing network it can be over before it returns. Until phase A2.1 the 64 was the limit of
both, so after a stall one endpoint could open and close 64 connections while the others
waited. An attempt that ends at once now ends the endpoint's turn as well. The next slot, which
is already due, makes the next turn begin without a wait.

**Whose event is it.** Both kinds of sockets are in one poller. A token is the endpoint's
index, one bit for the purpose, and a generation of 31 bits that goes up when that socket is
closed. An event whose generation is not the current one is dropped and counted, so a
descriptor number that the kernel gives out again cannot carry an old event to a new socket,
and an RPC event can never end a handshake.

**Latency** runs from just before `connect_start` to the clock reading taken right after the
wait that reported the socket, or right after the call when that connected at once. It is
the time this client needed to establish a connection, as the client saw it: the network's
round trip, the two systems' work, and the client's own delay in noticing. It is not a
measurement of the round trip on the wire, and nothing in the output calls it one.

**The end of the time allowed** is one rule for every way in which an attempt can end: what
became known after no more than the time allowed counts, exactly at the limit included, and
what became known later is lost.

| How it ends | Reference (`socket2` 0.6.7, `connect_timeout`) | Here |
| --- | --- | --- |
| Connected within the call | Counts, however long the call took | Counts up to the time allowed, and is lost after it |
| Refused within the call | An error reply, however long the call took | An error reply up to the time allowed, and lost after it |
| Connected or refused while waiting | Counts if the kernel reported it, also when the thread woke late | Counts if the wait that reported it returned in time |
| No end | Given up at the limit, or up to 1 ms before, since `poll` takes whole milliseconds rounded down | Given up at the limit, to the nanosecond of the timer |
| The time allowed begins | after `connect` has returned | just before `connect` is called |

These are deliberate deviations. The reference's rule lets an answer count that took longer
than the limit, when the client was slow to look. Then one and the same late answer is an
answer or a loss by chance. The RPC probes of both programs have the strict rule already. The
cases differ only when the client itself is held up around the limit, or the call takes that
long; on an ordinary run there is no difference to see.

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

`src/handshake_tests.blood` (phase A2.1) takes the state machine alone, with a network whose
attempts take as long as the test says: connected at once, refused at once, and both while
waiting, each one nanosecond before, at and after the limit; a backlog of 51 slots whose
attempts all succeed or all fail at once, one to a turn; and 64 slots that are too old
together with one attempt. Five of its nine tests fail on the code of phase A2.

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
- After a stall the overdue handshakes are made one a turn. With a server whose connections
  take long, they wait for each other as they always did.

## Conditions to revisit

If a processor profile ever shows connecting and closing to be a cost at many endpoints.
