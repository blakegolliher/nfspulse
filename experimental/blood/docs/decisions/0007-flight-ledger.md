# 0007. Calls in flight in a ring indexed by XID

State: accepted.

## Problem

Calls overlap, and a server answers them in any order. For each reply the prober must find
the call it answers; at each turn it must find the calls whose deadline has passed and the
earliest deadline still ahead. With a 1 ms interval and a 60 s timeout against a server that
has stopped answering, 60,000 calls are in flight on one connection.

## Relevant Rust implementation

`src/prober.rs` keeps a `VecDeque<OutstandingProbe>` in the order of sending and searches it
from the front for a reply's XID. Deadlines are in sending order, so expiry takes from the
front. The search costs as much as there are calls in flight.

## Blood-native alternatives

1. The same queue with a search. `std.VecDeque` exists, but has no way to change an element
   in place.
2. A hash map from XID to call, and a queue for the deadlines.
3. A ring indexed by XID: the calls of one connection have consecutive XIDs, so a reply's
   XID minus the oldest open XID is its position.

## Selected approach

Alternative 3, in `flights.blood`. `Flights` owns the XID numbering of its connection
(`next_xid`), which is what makes the positions exact.

- A `Vec` of seats whose length is a power of two, 32 at first, doubling when full.
- `launch` puts a flight in the next seat. `land(xid)` computes
  `age = xid.raw.wrapping_sub(oldest_xid)` and, if that is within the open range and the seat
  is still open, takes the flight. An unknown XID, a repeated one and one from before the
  ring's start all give `None`.
- Seats are given back from the old end as soon as the oldest is closed, so the ring holds
  the span from the oldest open call to the newest.
- `take_overdue(now)` and `next_deadline()` look at the old end only: deadlines are in
  sending order because the timeout is the same for every call and the clock does not run
  backwards.

## Reasoning

Finding a call is one subtraction and one index, with no hashing and no allocation, however
many calls are in flight. The numbering wraps at 2^32 without a special case, because the
subtraction wraps. It is the kind of improvement the brief has in mind: the product behaves
the same, and the implementation uses what the problem gives for free.

## Tradeoffs

More code than a queue with a search (about 160 lines with comments), and an invariant to keep: XIDs are
consecutive for the life of the ledger. A new connection therefore starts a new ledger; the
reference starts a new queue too.

## Evidence

`flights_tests.blood`: 20 tests, among them wrap-around of the XID (in-flight calls on both
sides of the wrap, a stale reply from before it, growth while the calls span it), growth
while calls are in flight, and a model-based property test that drives the ring and a plain
searched list with the same random operations and compares every answer. The mutation check
plants 9 defects in the file.

The size of the ring is tested four ways (phase A0): two hand-calculated worst cases, two
property tests that drive a model of the prober's turn with random stalls and replies, two
runs of the prober's own loop on the simulated host, after which the test looks at the ring
(`prober_tests.blood`), and an exhaustive search. `scripts/ring-bound-search.py` visits
every state that any placement of stalls can reach in a small model of the loop, for seven
small settings. In each it finds exactly `2q + 2 + ceil(2 * timeout / interval)` calls at
most, which is never more than `4q + 4`, equals it in one of the seven, and is more than
`3q + 3` in five of them.

**Phase A1.** The bound above belonged to the loop of milestone 1, which is gone. For the
reactor's turn the search, over 16 settings with one timetable and 8 with two, finds at
most `3q + 3 + B` calls, where `B = 4` is what an endpoint may write in a turn, and
`6q + 6 + B` with a second timetable on the connection;
[0014](0014-resource-policy.md) has the argument, the budget that follows from it, and
[capacity.md](../capacity.md) the table and the measured memory. `flights_tests.blood` has
19 tests now, with the section on the ring's size rewritten for the reactor's turn, and
the mutation check plants 14 defects in the file. A seat was measured at 48 bytes, and the
ring gives its seats back when it is empty.

## Known limitations

One slow call holds its seat and every seat after it until it is answered or expires.

The ring is bounded, and the bound is larger than milestone 1 said. The table is that of
phase A0, for the loop of milestone 1; the figures for the reactor are in
[capacity.md](../capacity.md). With `q = timeout / interval`:

| When | Calls in the ring, at most | Defaults (2 s, 100 ms) | Extremes (60 s, 1 ms) |
| --- | --- | --- | --- |
| The loop keeps up | `q + 1` | 21, in 32 seats | 60,001, in 65,536 seats |
| The client is held up while the loop waits | `3q + 3` | 63, in 64 seats | 180,003, in 262,144 seats |
| The client is held up anywhere, also between two writes of a turn | `4q + 4` | 84, in 128 seats | 240,004, in 262,144 seats |

The loop sends what is due before it gives up what is overdue (the reference's order, which
decides the order of the outcomes), so after a stall the calls that came due leave while the
overdue ones are still in the ring. That gives the second row. The third needs a stall in
the middle of a turn: calls that are written long after the clock reading that chose them
stay in the ring for a timeout from the write, while their slots are a timeout older than
that. Phase A0 first took the second row for the whole truth; the argument in
`flights_tests.blood` covers both. The reference's queue has the same bounds, since it does
the same things in the same order.

At the extreme settings the ring is 12 MiB for one endpoint (262,144 seats of 48 bytes,
measured in phase A1). Since phase A1 it goes back to its first size when it is empty;
until then an endpoint that once needed a large ring keeps it.

## Conditions to revisit

If a later milestone gives calls of one connection different timeouts (GETATTR and NULL
share one in the reference), deadlines would no longer be in sending order and expiry would
need another structure.
