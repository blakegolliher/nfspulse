# 0007. Calls in flight in chunks of seats indexed by XID

State: accepted. In phase A2 the ring became a list of chunks, and losing calls became work
that is done a piece at a time; "Phase A2" below has both. The sections before it describe
the ring of milestone 1 and phase A1, whose way of finding a call is unchanged.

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

## Phase A2: chunks, and losses in pieces

**Problem.** The reactor of phase A2 may not do an unbounded amount of work for one endpoint
in one turn. The ring broke that twice. Growing it copied every call in flight into a ring of
double the size: 65,536 seats of 48 bytes at the extreme settings, in the middle of the turn
in which a request was due. And losing a connection, or a long stall, reported every call in
flight in one step.

**Selected.** Seats come in chunks of 64 (3 KiB). A table names the chunks; chunk `n` is at
place `n` modulo the table's length. A ledger that needs more seats gets one chunk, and no
call is ever moved. The table doubles when its chunks no longer fit, which copies 24 bytes for
each chunk and not for each call: 2,048 entries at the extreme. A chunk goes back when its last seat does,
except one that is kept, so a ledger that hovers around the end of a chunk allocates nothing.

A lost connection no longer takes its calls out. `doom` marks them, which is one assignment,
and `settle` gives up one call at a time: those that are doomed, then those whose deadline has
come. The caller decides how many it takes in a turn (`SETTLES_PER_TURN`, 256) and asks
`next_due` whether more are waiting. A reply cannot answer a doomed call, and no call of the
new connection is settled before the doomed ones, so each slot still has one outcome.

The XIDs belong to the endpoint and go on across connections, so a reply to a call of the old
connection is never taken for one of the new, and the number of a request that could not be
written is used up (`skip_xid`). A slot that is refused before its write uses none.

**Size.** The stale slot that is no longer written lowers the bound from `3q + 3 + B` calls to
`2q + 2 + B` ([0014](0014-resource-policy.md)).

**Evidence.** `flights_tests.blood` has 28 tests. Among them: no allocation for a growing ledger is
larger than a chunk or the table; the chunks go as the seats do; the peak is remembered; and
the model-based property test, now with lost connections and skipped numbers, against a plain
searched list. `reactor_a2_tests.blood` runs reconnections by the hundred across the wrap of
the XIDs with duplicate, late and foreign replies, and compares slot, XID and server log.

**Tradeoff.** Two memory accesses to find a call where the ring had one.

**Corrected in phase A2.1.** While the table doubles there are two tables. The figures of phase
A2 left the smaller one out. The ledger now notes the most it ever had (`most_bytes`), the model
has two figures (`retained_bytes_for`, `peak_bytes_for`), and the budget is held against the
second. The review accepted the chunks, and nothing else in the ledger has changed.

## All 2^32 identifiers used up (phase A2.1)

Two things are easily taken for one.

**Numerical wraparound** is an XID of 0 after one of `0xffffffff`. It happens once in every
2^32 calls, and with a random first XID it can happen in the first minute. The ledger
subtracts modulo 2^32, so it does not matter. This is tested on both sides of the wrap.

**Reuse** is the same XID sent twice on one connection, which begins with call number 2^32
after the connection was made. At one probe a millisecond that is after 49.7 days, at the
default 100 ms after 13.6 years, and after half of that with two timetables. The ledger holds
at most some 240,000 calls, so two calls of one number are never in flight together and no
outcome is lost or doubled by it. What is left is this: a reply that the server held back for
all of that time, or sent twice that far apart, would be taken for the answer to the new
call. Within one turn of the 2^32 such a reply is recognised as old; a whole turn later it
cannot be told from a new one. `flights_tests.blood` shows it in a test called a known limit.
The reference has the same property.

A lost connection ends the danger, since its replies go with it. So it takes one TCP
connection that lasts for 2^32 calls, and a server that answers one of them a whole turn late.

**Proposed mitigation, not built.** Count the calls of a connection. At a limit far below
2^32 (proposed: 2^31, 24.8 days at 1 ms), and with no call in flight, close the connection
and dial again, as after a lost one but without the note and without a loss. If no such
moment comes in the 2^20 calls that follow, close it all the same: what is in flight then is
lost as with any lost connection, and that is said. So no XID is ever sent twice on one
connection. The ledger does not change.

**How to test it without billions of calls.** The limit is a field of the endpoint, as the
timeout is. A test sets it to 100, runs 1,000 slots on the simulated network, and expects ten
connections, no XID twice on one of them, every slot with one outcome, and none lost. A second
test uses what exists today: `after(first_xid, calls)` in `flights_tests.blood` gives a
ledger the state it has after any number of calls, which a test shows to be the same state as
after making them, and steps over the 2^32nd. When to build it is a question for the review;
phase B1, which touches the same path for the second timetable, is the proposal.

## Known limitations

One slow call holds its seat and every seat after it until it is answered or expires.

The ring was bounded, and the bound was larger than milestone 1 said. The table is that of
phase A0, for the loop of milestone 1; the figures of today are in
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

## Conditions to revisit

If a later milestone gives calls of one connection different timeouts (GETATTR and NULL
share one in the reference), deadlines would no longer be in sending order and expiry would
need another structure.
