# 0022. A connection is replaced before its transaction identifiers repeat

State: **Accepted** (phase B1). Proposed in phase A2.1 as the mitigation of risk R19
([0007](0007-flight-ledger.md), "All 2^32 identifiers used up").

## Problem

An XID is a number of 32 bits that counts up with every call. After 2^32 calls on one
connection a number is sent for the second time. A reply that the server held back for that
long would be taken for the answer to the new call, and a probe would get a latency that was
never measured.

With GETATTR beside NULL an endpoint makes twice as many calls, so the day comes in half the
time: after 24.8 days at an interval of 1 ms.

## Relevant Rust implementation

None. The reference has the same property and does nothing about it.

## Blood-native alternatives

1. **Leave it as a known limit.** It takes a connection that lives for weeks and a reply that
   is late by as much.
2. **Remember what was given up**, and refuse a reply to such a number. That is a second
   ledger without a bound on its size.
3. **Replace the connection in time.** No reply of an old connection arrives on a new one.

## Selected approach

Alternative 3. An endpoint counts the calls of its connection. From 2^31 on
(`CALLS_PER_CONNECTION`) it waits for a moment without a call in flight, closes the
connection and dials again at once. Slots that come due until the new connection is there wait
for it, and leave then, in order. No probe is lost by the replacement, and one that had to
wait for more than a millisecond counts as a late send.

If the next 2^20 calls (`CALLS_TO_FIND_A_GAP`) bring no such moment, the connection is given
up with what is in flight on it. Those probes are lost, and a note says why.

If the server turns out to be gone when it is dialled, the endpoint is down like any other.

## Reasoning

With a server that answers within the interval, there is a moment without a call in flight
after nearly every reply, so the replacement costs one handshake in twelve days. Half of the
range of numbers leaves a margin that the second limit cannot use up.

Waiting for the new connection is an exception to the rule that a slot without a connection is
lost. The rule is there because such a slot says something about the server. Here the client
closed a good connection for its own reasons, and a loss would be one that the server did not
cause.

## Tradeoffs

A difference from the reference that nobody will see in an ordinary run, and one more state in
the endpoint (`replacing`).

The wait shows as a late send and is not hidden.

## Evidence

The results are in [validation-b1.md](../validation-b1.md). Both limits are fields of the endpoint
(`replace_after`), so that `export_tests.blood` can replace connections after some tens of
calls: none lost and none late on a fast network, the slots that wait on a slow one, a server
that is gone at the replacement, and a connection that never has a gap.

## Known limitations

No run has made 2^31 calls. The tests lower the limit.

## Conditions to revisit

A server that is slower than the interval for weeks: the second limit then costs the probes in
flight once in twelve days.
