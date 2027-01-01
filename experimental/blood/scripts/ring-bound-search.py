#!/usr/bin/env python3
"""Searches every placement of stalls for the most calls one endpoint's ledger can hold.

`src/flights.blood` keeps an endpoint's calls in flight in a ledger, and `src/capacity.blood`
says how large it can get. With `q = timeout / interval` in whole numbers and `B` the most
requests an endpoint writes in one turn of the reactor (`SENDS_PER_TURN` in
`src/endpoint.blood`), it is at most

    2 * (q + 1) + B        for one timetable, and
    4 * (q + 1) + B        for two timetables that share the connection,

whenever the client is held up and for however long. The second figure is for the GETATTR
probes of a later phase, which are due half an interval after the NULL probes. An argument
for such a figure can be wrong, and the first one for the loop of milestone 1 was. So this
script does not argue: on a small model of what the reactor does for one endpoint, for a few
small settings, it visits every state that any choice of stalls, lost connections and slots
lost without a write can reach, and notes the most calls that were ever in the ledger.

The model is one turn for one endpoint, against a server that answers nothing. An answer only
empties a seat, and never changes when the client writes or when it gives a call up.

  1. If no batch is unfinished: read the clock. The slots due by that reading are the batch.
  2. Go through the batch in the order of its slots. Before each write, read the clock again:
     a slot that is further behind that reading than the timeout is not written. Otherwise
     its call is in the ledger until that reading plus the timeout. After `B` writes the rest
     of the batch waits for the next turn.
  3. Read the clock. Calls whose deadline has come leave the ledger, and so do the calls of a
     connection that was lost, oldest first and at most `K` of them (`SETTLES_PER_TURN`).
  4. If the batch is finished and nothing is overdue, wait until the next slot or the next
     deadline, whichever is first. If not, the next turn follows at once.

The client can be held up before every one of those clock readings, for any whole number of
ticks from none to two timeouts and an interval.

The model leaves the adversary more freedom than the program does, so that nothing the
program can do is missing from it:

  * A turn may write fewer than `B` calls, or none, and leave the rest of its batch to the
    next turn. The program does that when a turn has used up its budget of slots
    (`SLOTS_PER_TURN`) on slots that were too late to send.
  * Any slot may be lost without a write. The program does that while it has no connection,
    and for the slots that came due during an attempt to connect.
  * The connection may be lost before the writes of any turn, and be there again at once. The
    calls in the ledger are then overdue, whatever their deadlines. The program waits at
    least 250 ms before it connects again.

`B` is 4 and `K` is 256 in the program. What matters for the bound is that `K` is not smaller
than `B`: then a ledger with a backlog of overdue calls shrinks with every turn. The model
takes `K` equal to `B`, the worst case of that rule, and in some settings larger.

For each setting the script prints the most calls it found, and expects exactly

    ceil(2 * timeout / interval) + min(B, q + 1)

for one timetable, which is never more than `2 * (q + 1) + B`. With two timetables it expects
no more than `4 * (q + 1) + B`.

Before phase A2 the batch's reading alone decided what was written, so a batch that was held
up half way could write calls for slots that had grown too old, and the limit was
`3 * (q + 1) + B`. `--weaker-check` runs the model with a check before each write that lets a
slot be one interval older than the timeout, and expects the search to find more calls than
it should: a search that could not tell would be worth nothing.

This is a check on a model written from a reading of the program. That the program is what the
model says is shown by a test of `src/prober_tests.blood` ("the stalls that fill the ledger
most leave 2q + 2 calls and a turn's writes in it, and each call is lost once"), which puts
the program itself through stalls of the kind that `--witness` shows. `src/flights_tests.blood`
puts a ledger through the same turn with stalls at random, and `src/capacity_tests.blood`
holds the capacity model to the same figures.

    scripts/ring-bound-search.py            # every setting
    scripts/ring-bound-search.py --quick    # the settings that take a few seconds
    scripts/ring-bound-search.py --weaker-check    # the settings of --quick, with a wrong check
    scripts/ring-bound-search.py --witness 1,3,2,2    # how the worst case of a setting comes about
    scripts/ring-bound-search.py --witness 2,3,2,2,1  # the same with a second timetable, 1 tick after the first

Exit status 0 if every setting gave what is expected, 1 if not.
"""
import sys

# (interval, timeout, B, K) in ticks and calls. Small, because the search visits every state.
QUICK = [(1, 1, 1, 1), (1, 1, 2, 2), (1, 1, 4, 4), (1, 2, 1, 1), (1, 2, 1, 3), (2, 2, 1, 1), (2, 2, 2, 2), (2, 3, 1, 1), (2, 1, 2, 2)]
SLOW = [(1, 2, 2, 2), (1, 2, 2, 5), (2, 3, 2, 2), (1, 3, 1, 1), (3, 4, 1, 1), (3, 4, 2, 2), (2, 4, 1, 1), (3, 5, 1, 1)]
# (interval, timeout, B, K, offset of the second timetable).
QUICK_TWO = [(2, 2, 1, 1, 1), (2, 1, 2, 2, 1), (3, 1, 2, 2, 1)]
SLOW_TWO = [(2, 2, 2, 2, 1), (2, 3, 1, 1, 1), (3, 3, 1, 1, 1), (3, 3, 2, 2, 1)]


class Model:
    """The turns of one endpoint. `offset` is the second timetable's, or None for one."""

    def __init__(self, interval, timeout, sends, settles, offset=None, slack=0):
        self.interval = interval
        self.timeout = timeout
        self.sends = sends
        self.settles = settles
        self.offset = offset
        # How much older than the timeout a slot may be and still be written: 0 in the program.
        self.oldest = timeout + slack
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

    def normal(self, now, next_slot, last, ring):
        """The state, moved by whole intervals so that `now` is in the first one.

        `last` is the last slot of an unfinished batch, or None. Slots that no later reading
        can find in time are dropped from the front of the timetable. The calls of a lost
        connection have the deadline None, and a deadline that has passed is as good as one.
        """
        while self.due(next_slot) < now - self.oldest:
            next_slot += 1
        if last is not None and next_slot > last:
            last = None
        intervals = now // self.interval
        shift = intervals * self.interval
        slots = intervals * self.per
        # A batch whose slots were all too old is over, and its slots are not taken again.
        return (now - shift, next_slot - slots, None if last is None else last - slots,
                tuple(None if d is None or d <= now else d - shift for d in ring))

    def turns(self, state):
        """Every state that one turn can lead to, with the most calls the ledger held in it."""
        now, next_slot, last, ring = state
        # The connection may have been lost since the last turn.
        for lost in ((False, True) if any(d is not None for d in ring) else (False,)):
            before = tuple(None for _ in ring) if lost else ring
            if last is not None:
                yield from self.rest_of_turn(now, next_slot, last, before, ("lost" if lost else "kept", "go on", now))
                continue
            wake = self.due(next_slot)
            if before:
                wake = min(wake, now if before[0] is None else before[0])
            earliest = max(now, wake)
            for reading in range(earliest, earliest + self.cap + 1):
                up_to = self.last_due(reading)
                yield from self.rest_of_turn(reading, next_slot, up_to if up_to >= next_slot else None, before,
                                             ("lost" if lost else "kept", "read", reading))

    def writes(self, now, next_slot, last, left):
        """Every way to write up to `left` calls for slots from `next_slot` to `last`: the
        slots in their order, each with the reading just before its write."""
        yield ()
        if left == 0 or last is None:
            return
        for slot in range(next_slot, last + 1):
            for at in range(now, now + self.cap + 1):
                if at - self.due(slot) > self.oldest:
                    break
                for more in self.writes(at, slot + 1, last, left - 1):
                    yield ((slot, at),) + more

    def rest_of_turn(self, now, next_slot, last, ring, how):
        for written in self.writes(now, next_slot, last, self.sends):
            after = ring + tuple(at + self.timeout for _, at in written)
            most = len(after)
            first_left = written[-1][0] + 1 if written else next_slot
            last_write = written[-1][1] if written else now
            for settled_at in range(last_write, last_write + self.cap + 1):
                overdue = 0
                while overdue < len(after) and overdue < self.settles and (after[overdue] is None or after[overdue] <= settled_at):
                    overdue += 1
                kept = after[overdue:]
                # Any number of the slots that were not written may be lost without a write.
                for next_after in range(first_left, last + 2) if last is not None else (next_slot,):
                    if not written and overdue == 0 and settled_at == now and last is not None and next_after == next_slot:
                        continue
                    step = how + ("write (slot, at)", written, "settle", overdue, "at", settled_at, "next slot", next_after)
                    yield most, self.normal(settled_at, next_after, last if last is not None and next_after <= last else None, kept), step


def search(model):
    """The most calls in the ledger over every reachable state, the number of states, and the
    way to the turn that held the most."""
    start = model.normal(0, 0, None, ())
    came_from = {start: None}
    frontier = [start]
    most = 0
    at_most = (start, None)
    while frontier:
        state = frontier.pop()
        for in_ledger, after, step in model.turns(state):
            if in_ledger > most:
                most = in_ledger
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


def check_one(interval, timeout, sends, settles):
    q = timeout // interval
    most, states, _ = search(Model(interval, timeout, sends, settles))
    expected = -(-2 * timeout // interval) + min(sends, q + 1)
    limit = 2 * (q + 1) + sends
    good = most == expected and most <= limit
    print(f"{'ok   ' if good else 'WRONG'} one timetable, interval {interval}, timeout {timeout}, {sends} writes and {settles} settled to a turn:"
          f" at most {most} calls in the ledger over {states} states; expected {expected}; 2(q + 1) + B is {limit}", flush=True)
    return good


def check_two(interval, timeout, sends, settles, offset):
    q = timeout // interval
    most, states, _ = search(Model(interval, timeout, sends, settles, offset))
    limit = 4 * (q + 1) + sends
    good = most <= limit
    print(f"{'ok   ' if good else 'WRONG'} two timetables {offset} apart, interval {interval}, timeout {timeout}, {sends} writes and {settles} settled to a turn:"
          f" at most {most} calls in the ledger over {states} states; 4(q + 1) + B is {limit}", flush=True)
    return good


def check_weaker():
    """With a check that is one interval too lenient, every setting must give more calls than
    are expected, or the search could not have told."""
    noticed = True
    for interval, timeout, sends, settles in QUICK:
        most, states, _ = search(Model(interval, timeout, sends, settles, slack=interval))
        expected = -(-2 * timeout // interval) + min(sends, timeout // interval + 1)
        noticed = noticed and most > expected
        print(f"{'noticed' if most > expected else 'MISSED '} a check one interval too lenient, interval {interval}, timeout {timeout}, {sends} writes and {settles} settled to a turn:"
              f" at most {most} calls over {states} states, where {expected} are right", flush=True)
    return noticed


def show_witness(numbers):
    model = Model(*numbers)
    most, states, path = search(model)
    print(f"at most {most} calls in the ledger over {states} states. One way there; the times of a state are counted from"
          f" the start of the interval it is in:")
    for state, step in path:
        now, next_slot, last, ring = state
        batch = "no batch" if last is None else f"a batch up to slot {last}"
        print(f"  at {now}, next slot {next_slot}, {batch}, deadlines in the ledger {list(ring)}")
        if step is not None:
            print(f"      {step}")


def main():
    arguments = sys.argv[1:]
    if arguments[:1] == ["--witness"]:
        show_witness([int(text) for text in arguments[1].split(",")])
        return 0
    if arguments == ["--weaker-check"]:
        return 0 if check_weaker() else 1
    quick = arguments == ["--quick"]
    as_expected = True
    for setting in QUICK if quick else QUICK + SLOW:
        as_expected = check_one(*setting) and as_expected
    for setting in QUICK_TWO if quick else QUICK_TWO + SLOW_TWO:
        as_expected = check_two(*setting) and as_expected
    return 0 if as_expected else 1


if __name__ == "__main__":
    sys.exit(main())
