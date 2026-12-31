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

`flights_tests.blood`: 12 tests, among them wrap-around of the XID, growth while calls are
in flight, and a model-based property test that drives the ring and a plain searched list
with the same random operations and compares every answer. The mutation check plants 7
defects in the file.

## Known limitations

One slow call holds its seat and every seat after it until it is answered or expires, so the
ring is as large as the calls sent within one timeout: 60,000 seats at the extreme settings
(a 1 ms interval and a 60 s timeout). That is bounded, and it is the same bound as the reference's queue.

## Conditions to revisit

If a later milestone gives calls of one connection different timeouts (GETATTR and NULL
share one in the reference), deadlines would no longer be in sending order and expiry would
need another structure.
