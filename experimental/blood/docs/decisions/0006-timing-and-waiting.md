# 0006. Where the clock is read, and how the loop waits

State: accepted.

## Problem

The numbers nfspulse reports are differences of clock readings. Where the readings are
taken, how the loop waits between events, and what happens when two things fall on the same
instant, decide what the numbers mean. All of it must be the reference's, because "measurement
semantics" is the part of the product that may not change.

## Relevant Rust implementation

`src/prober.rs`, one loop for each connection:
`reconnect_if_due → send_due_probes → expire_overdue_probes → finished? → wait_for_replies → read`.

- A probe is due at `start + offset + n × interval`. The loop waits until the earlier of the
  next due time and the next deadline, with `poll` and a nanosecond timeout (through rustix;
  the reference's notes say a millisecond timeout made sends late).
- `sent_at` is read just before the one `write` of the call. `received_at` is read right
  after the `read`, before decoding. Latency is their difference.
- Deadline = `sent_at + timeout`. A probe is expired when `now >= deadline`. A reply with
  `received_at > deadline` is lost even if the loop had not expired its probe yet.
- A send is late if `sent_at - due > 1 ms`. If `now - due > timeout` the probe is not sent,
  and is lost and late.
- The run starts 50 ms after start-up.

## Blood-native alternatives

For the waiting:

1. `std.sys.Clock.sleep` to the next slot, then a non-blocking read. Microsecond resolution,
   and deaf to replies while it sleeps.
2. `std.sys.Poll.wait` with a nanosecond timeout: one wait that ends for a reply or at the
   next due time or deadline.
3. A task for each timer, with `std.tasks.sleep`.

For the rules: none. They are kept.

## Selected approach

Alternative 2, and the reference's rules without change:

- `schedule.blood` gives each slot its absolute due time. It reads no clock.
- `send_probe` encodes into the reused buffer, reads the clock (`sent_ns`), and writes with
  one `send`. The deadline is `sent_ns + timeout_ns`.
- `wait_for_replies` waits for the socket to be readable for at most
  `min(next due, next deadline) - now`.
- `read_replies` makes one `recv` and reads the clock (`received_ns`) right after it, before
  the bytes are looked at. Every record completed by that read gets that one reading.
- `outcome_of`: `received_ns > deadline_ns` is a loss. `take_overdue(now)` expires flights
  with `now >= deadline_ns`.
- Tie rules, each with a test: a reply read at exactly its deadline is an answer; a reply
  read one nanosecond later is a loss; a probe exactly 1 ms behind is not late and one
  nanosecond more is; a probe exactly one timeout behind is still sent.

The first of these rules is about the reading of the clock, not about the wire. When a reply
arrives in the very nanosecond of its deadline, whether the loop reads it before it expires
the probe depends on what else is due at that instant. On a real clock the case does not
occur in practice; the random scripts of `prober_tests` leave it out for that reason, and
the reference behaves the same way.

All times are unsigned 64-bit nanoseconds on the monotonic clock (`std.sys.Clock.now()`).
The wall clock is read once, for the XID seed.

## Reasoning

One wait for both the socket and the timetable is what lets a reply be stamped as soon as it
arrives while the next send is still on time. It is also the form that extends to many
sockets (0008). Reading the clock before the write, rather than after, charges the cost of
the write to the latency, as the reference does: the user's own NFS client would pay it too.

## Tradeoffs

A latency includes the time from the kernel making the socket readable to this thread
running again. On a client short of CPU that is the largest error in the measurement. The
reference has the same error and reports it the same way (late sends).

## Evidence

- Wake-up lateness of the three ways to wait: `experiments/timing.blood`, numbers in
  [feasibility.md](../feasibility.md).
- The rules: `prober_tests.blood`, on the simulated clock.
- Where the clock is read: on the simulated host a write and a read take no time, so a test
  could not tell a reading before a system call from one after it. Since phase A0 a test
  layer makes them take time (`SlowSocket`), and a latency must include both: the reading
  before the write, and the reading after the read. A stepping clock shows that one reading
  serves every reply of a read: the order of two replies within a read changes neither
  latency.
- A reply at its deadline: both outcomes are tested. Read first, it counts. If the poller
  reports the timeout first, the probe is given up and the reply answers nothing. The
  reference has the same two outcomes, for a reply read at the nanosecond of its deadline.
- Against the reference on a real socket: `scripts/compare-probe.py`. For both programs the
  middle time between calls at the server is within 0.02 ms of the interval, there is no
  drift over half a run (within 1 ms), no latency is below the server's own delay, and the
  middle latency is within 0.8 ms above it. The figures are in
  [validation-m1.md](../validation-m1.md).

## Known limitations

- On a kernel before 5.11, `std.sys.Poll.wait` falls back to millisecond timeouts (risk R4).
- A latency ends when the read returns, not when the reply arrived. A reply that arrived in
  time and is read after its deadline, because the client was held up, is a lost probe. That
  is the reference's rule and is kept; it charges a stalled client's delay to the server.

## Conditions to revisit

If milestone 6 has to support kernels before 5.11; or if measurements on a quiet machine
show the wait waking later than the reference's.
