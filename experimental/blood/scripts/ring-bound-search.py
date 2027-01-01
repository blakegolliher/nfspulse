#!/usr/bin/env python3
"""Searches every placement of stalls for the most calls the ledger's ring can hold.

`src/flights.blood` keeps the calls in flight in a ring, and says how large the ring can get:
with `q = timeout / interval` in whole numbers, at most `4 * q + 4` calls, whenever the client
is held up. `src/flights_tests.blood` has the argument. An argument can be wrong, and an
earlier one for a smaller figure was, so this script checks the claim another way: on a small
model of the prober's loop, for a few small settings, it visits every state that any choice
of stalls can reach and notes the most calls that were ever in the ring.

The model is one turn of the loop against a server that answers nothing (an answer can only
empty a seat):

  1. read the clock; take the slots that are due by that reading and not yet handled; those
     further behind the reading than the timeout are not sent;
  2. for each slot to send, read the clock again and write the call: it is in the ring until
     that reading plus the timeout;
  3. read the clock; every call whose deadline has come leaves the ring;
  4. wait until the next slot or the next deadline, whichever is first.

The client can be held up before every one of those clock readings, for any whole number of
ticks from none to two timeouts and an interval.

For each setting the script prints the most calls it found and expects exactly

    2 * q + 2 + ceil(2 * timeout / interval)

which is never more than `4 * q + 4` and equals it when the timeout leaves more than half an
interval over (3 and 5 below). It also expects more than `3 * q + 3`, the smaller figure,
wherever the formula says so.

This is a check of the argument, on a model written from the same reading of the loop as the
argument. That the loop in `src/prober.blood` is what the model says is shown by the tests of
`src/prober_tests.blood`, which run the worst cases through the loop itself.

    scripts/ring-bound-search.py          # about a minute
    scripts/ring-bound-search.py --quick  # the settings that take a few seconds

Exit status 0 if every setting gave the expected figure, 1 if not.
"""
import itertools
import sys

# (interval, timeout) in ticks. Small, because the search visits every reachable state.
QUICK = [(1, 1), (1, 2), (2, 2), (2, 3), (3, 4)]
SLOW = [(1, 3), (3, 5)]


def most_in_ring(interval, timeout):
    """The most calls in the ring over every reachable state, and how many states there are."""
    cap = 2 * timeout + interval

    # A state is taken at the clock reading of step 1: the reading, the first slot not yet
    # handled, and the deadlines of the calls in the ring, oldest first. Two states that differ
    # by a whole number of intervals behave alike, so the reading is brought into the first
    # interval and everything else moved with it.
    def normal(now, next_slot, deadlines):
        intervals = now // interval
        shift = intervals * interval
        return (now - shift, next_slot - intervals, tuple(d - shift for d in deadlines))

    start = normal(0, 0, ())
    seen = {start}
    frontier = [start]
    most = 0
    while frontier:
        now, next_slot, deadlines = frontier.pop()
        # Step 1.
        due_slots = now // interval + 1
        to_send = [slot for slot in range(next_slot, due_slots) if now - slot * interval <= timeout]
        # Steps 2 and 3, for every choice of stalls. Many choices leave the same ring behind.
        after_the_turn = set()
        for written in itertools.combinations_with_replacement(range(now, now + cap + 1), len(to_send)):
            ring = deadlines + tuple(at + timeout for at in written)
            most = max(most, len(ring))
            last = written[-1] if written else now
            for expired_at in range(last, now + cap + 1):
                left = tuple(deadline for deadline in ring if deadline > expired_at)
                # Step 4.
                wake = due_slots * interval
                if left:
                    wake = min(wake, left[0])
                after_the_turn.add((max(wake, expired_at), left))
        for wake, left in after_the_turn:
            for late in range(cap + 1):
                state = normal(wake + late, due_slots, left)
                if state not in seen:
                    seen.add(state)
                    frontier.append(state)
    return most, len(seen)


def main():
    settings = QUICK if sys.argv[1:] == ["--quick"] else QUICK + SLOW
    as_expected = True
    for interval, timeout in settings:
        q = timeout // interval
        expected = 2 * q + 2 + -(-2 * timeout // interval)
        most, states = most_in_ring(interval, timeout)
        good = most == expected and most <= 4 * q + 4
        as_expected = as_expected and good
        print(f"{'ok  ' if good else 'WRONG'}  interval {interval}, timeout {timeout}: at most {most} calls in the ring over {states} states;"
              f" expected {expected}; 3q + 3 is {3 * q + 3}, 4q + 4 is {4 * q + 4}", flush=True)
    return 0 if as_expected else 1


if __name__ == "__main__":
    sys.exit(main())
