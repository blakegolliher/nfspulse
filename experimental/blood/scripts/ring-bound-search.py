#!/usr/bin/env python3
"""Searches every placement of stalls for the most calls one endpoint's ledger can hold.

`src/flights.blood` keeps an endpoint's calls in flight in a ring, and says how large the ring
can get. With `q = timeout / interval` in whole numbers and `B` the most requests an endpoint
writes in one turn of the reactor (`SENDS_PER_TURN` in `src/endpoint.blood`), it is at most

    3 * q + 3 + B        for one timetable, and
    6 * q + 6 + B        for two timetables that share the connection,

whenever the client is held up and for however long. The second figure is for the GETATTR
probes of a later phase, which are due half an interval after the NULL probes. An argument
for such a figure can be wrong, and the first one for the loop of milestone 1 was. So this
script does not argue: on a small model of what the reactor does for one endpoint, for a few
small settings, it visits every state that any choice of stalls, lost connections and slots
lost without a write can reach, and notes the most calls that were ever in the ring.

The model is one turn for one endpoint, against a server that answers nothing. An answer only
empties a seat, and never changes when the client writes or when it gives a call up.

  1. If no batch is unfinished: read the clock. The slots due by that reading are the batch.
     Those further behind the reading than the timeout are not sent.
  2. Write the calls of some of the batch's slots, at most `B` of them. Each write has its own
     clock reading, and its call is in the ring until that reading plus the timeout.
  3. Read the clock. Every call whose deadline has come leaves the ring.
  4. If the batch is finished, wait until the next slot or the next deadline, whichever is
     first. If it is not, the next turn goes on with it at once.

The client can be held up before every one of those clock readings, for any whole number of
ticks from none to two timeouts and an interval.

The model leaves the adversary more freedom than the program does, so that nothing the
program can do is missing from it:

  * A turn may write fewer than `B` calls, or none, and leave the rest of its batch to the
    next turn. The program does that when a turn has used up its budget of slots
    (`SLOTS_PER_TURN`) on slots that were too late to send.
  * Any slot may be lost without a write. The program does that while it has no connection,
    and for the slots that came due during an attempt to connect.
  * The ring may be emptied before any write. The program does that when a connection ends.

For each setting the script prints the most calls it found, and expects exactly

    q + 1 + ceil(2 * timeout / interval) + min(B, q + 1)

for one timetable, which is never more than `3 * q + 3 + B`. With two timetables it expects
no more than `6 * q + 6 + B`.

This is a check on a model written from a reading of the program. That the program is what the
model says is shown by a test of `src/prober_tests.blood` ("the stalls that fill the ledger
most leave 3q + 3 calls and a turn's writes in it, and each call is lost once"). It puts the
program itself through stalls of the kind that `--witness` shows, with a probe every 10 ms,
59 ms to be answered and four writes to a turn, and finds 22 calls in the ring, which is what
the formula above gives. `src/capacity_tests.blood` holds the capacity model to the same
figures.

The settings of `--quick` take about ten seconds, all of them several minutes.

    scripts/ring-bound-search.py            # every setting
    scripts/ring-bound-search.py --quick    # the settings that take a few seconds
    scripts/ring-bound-search.py --witness 1,3,2    # how the worst case of one setting comes about
    scripts/ring-bound-search.py --witness 2,3,2,1  # the same with a second timetable, 1 tick after the first

Exit status 0 if every setting gave what is expected, 1 if not.
"""
import itertools
import sys

# (interval, timeout, B) in ticks and calls. Small, because the search visits every state.
QUICK = [(1, 1, 1), (1, 1, 2), (1, 1, 4), (1, 2, 1), (1, 2, 2), (2, 2, 1), (2, 2, 2), (2, 3, 1)]
SLOW = [(1, 2, 4), (2, 3, 2), (1, 3, 1), (1, 3, 2), (3, 4, 1), (3, 4, 2), (2, 4, 1), (3, 5, 1)]
# (interval, timeout, B, offset of the second timetable).
QUICK_TWO = [(2, 2, 1, 1), (2, 2, 2, 1), (2, 1, 2, 1)]
SLOW_TWO = [(2, 3, 1, 1), (2, 3, 2, 1), (3, 3, 1, 1), (3, 3, 2, 1), (3, 3, 2, 2)]


class Model:
    """The turns of one endpoint. `offset` is the second timetable's, or None for one."""

    def __init__(self, interval, timeout, sends, offset=None):
        self.interval = interval
        self.timeout = timeout
        self.sends = sends
        self.offset = offset
        self.per = 1 if offset is None else 2
        self.cap = 2 * timeout + interval

    def due(self, slot):
        """When slot number `slot` of the timetables together is due."""
        return (slot // self.per) * self.interval + (self.offset if slot % self.per else 0)

    def last_due(self, now):
        """The number of the last slot that is due at `now`."""
        intervals = now // self.interval
        second = self.offset is not None and now - intervals * self.interval >= self.offset
        return intervals * self.per + (1 if second else 0)

    def normal(self, now, left, next_slot, ring):
        """The state, moved by whole intervals so that `now` is in the first one.

        `left` is the number of slots of an unfinished batch that may still be sent. Slots
        that no later reading can find in time are dropped from the front of the timetable.
        """
        while self.due(next_slot) < now - self.timeout:
            next_slot += 1
        intervals = now // self.interval
        shift = intervals * self.interval
        return (now - shift, left, next_slot - intervals * self.per, tuple(d - shift for d in ring))

    def turns(self, state):
        """Every state that one turn can lead to, with the most calls the ring held in it."""
        now, left, next_slot, ring = state
        if left == 0:
            wake = self.due(next_slot)
            if ring:
                wake = min(wake, ring[0])
            earliest = max(now, wake)
            for reading in range(earliest, earliest + self.cap + 1):
                last = self.last_due(reading)
                if last < next_slot:
                    yield from self.rest_of_turn(reading, 0, next_slot, ring, ("read", reading, 0))
                    continue
                sendable = sum(1 for slot in range(next_slot, last + 1) if reading - self.due(slot) <= self.timeout)
                yield from self.rest_of_turn(reading, sendable, last + 1, ring, ("read", reading, sendable))
        else:
            yield from self.rest_of_turn(now, left, next_slot, ring, ("go on", now, left))

    def rest_of_turn(self, now, left, next_slot, ring, how):
        for count in range(0, min(self.sends, left) + 1):
            for written in itertools.combinations_with_replacement(range(now, now + self.cap + 1), count):
                deadlines = tuple(at + self.timeout for at in written)
                # The connection may end before any of the writes: the ring is emptied there.
                for emptied_before in [None] + list(range(count + 1)):
                    if emptied_before is None:
                        after = ring + deadlines
                        most = len(after)
                    else:
                        after = deadlines[emptied_before:]
                        most = max(len(ring) + emptied_before, len(after))
                    last_write = written[-1] if written else now
                    for expired_at in range(last_write, last_write + self.cap + 1):
                        kept = tuple(sorted(deadline for deadline in after if deadline > expired_at))
                        # Any number of the slots that were not written may be lost without a
                        # write. A turn that changes nothing at all is left out.
                        for left_after in range(0, left - count + 1):
                            if left > 0 and count == 0 and left_after == left and expired_at == now:
                                continue
                            step = how + ("write", written, "emptied before", emptied_before, "expire", expired_at, "left", left_after)
                            yield most, self.normal(expired_at, left_after, next_slot, kept), step


def search(model):
    """The most calls in the ring over every reachable state, the number of states, and the
    way to the turn that held the most."""
    start = model.normal(0, 0, 0, ())
    came_from = {start: None}
    frontier = [start]
    most = 0
    at_most = (start, None)
    while frontier:
        state = frontier.pop()
        for in_ring, after, step in model.turns(state):
            if in_ring > most:
                most = in_ring
                at_most = (state, step)
            if after not in came_from:
                came_from[after] = (state, step)
                frontier.append(after)
    path = []
    state, step = at_most
    path.append((state, step))
    while came_from[state] is not None:
        state, step = came_from[state]
        path.append((state, step))
    path.reverse()
    return most, len(came_from), path


def expected_of(interval, timeout, sends):
    q = timeout // interval
    return q + 1 + -(-2 * timeout // interval) + min(sends, q + 1)


def check_one(interval, timeout, sends):
    q = timeout // interval
    most, states, _ = search(Model(interval, timeout, sends))
    expected = expected_of(interval, timeout, sends)
    limit = 3 * q + 3 + sends
    good = most == expected and most <= limit
    print(f"{'ok   ' if good else 'WRONG'} one timetable, interval {interval}, timeout {timeout}, {sends} to a turn:"
          f" at most {most} calls in the ring over {states} states; expected {expected}; 3q + 3 + B is {limit}", flush=True)
    return good


def check_two(interval, timeout, sends, offset):
    q = timeout // interval
    most, states, _ = search(Model(interval, timeout, sends, offset))
    limit = 6 * q + 6 + sends
    good = most <= limit
    print(f"{'ok   ' if good else 'WRONG'} two timetables {offset} apart, interval {interval}, timeout {timeout}, {sends} to a turn:"
          f" at most {most} calls in the ring over {states} states; 6q + 6 + B is {limit}", flush=True)
    return good


def show_witness(numbers):
    model = Model(*numbers)
    most, states, path = search(model)
    print(f"at most {most} calls in the ring over {states} states. One way there; the times of a state are counted from"
          f" the start of the interval it is in:")
    for state, step in path:
        now, left, next_slot, ring = state
        print(f"  at {now}, {left} of a batch left, next slot {next_slot}, deadlines in the ring {list(ring)}")
        if step is not None:
            print(f"      {step}")


def main():
    arguments = sys.argv[1:]
    if arguments[:1] == ["--witness"]:
        show_witness([int(text) for text in arguments[1].split(",")])
        return 0
    quick = arguments == ["--quick"]
    as_expected = True
    for setting in QUICK if quick else QUICK + SLOW:
        as_expected = check_one(*setting) and as_expected
    for setting in QUICK_TWO if quick else QUICK_TWO + SLOW_TWO:
        as_expected = check_two(*setting) and as_expected
    return 0 if as_expected else 1


if __name__ == "__main__":
    sys.exit(main())
