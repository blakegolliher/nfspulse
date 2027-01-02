# 0023. JSON lines are made in parts by the probing thread, and a run whose reader never reads ends

State: **Accepted** (phase B3). What happens when nobody reads is a choice the owner may want to
make differently; see "Conditions to revisit".

## Problem

With `--json` a run writes one object for each second. A line is final, so it can only be written
when every probe of its second has an outcome. Three things follow.

Somebody has to keep the samples of the seconds that are not written yet, and turn them into a
line. For many endpoints that is some work, and it may not delay a probe.

A line is a result, and a result may not be left out ([0015](0015-output-isolation.md)).

And the reader may stop reading, as a pager does. A run without an end then makes lines that
nobody takes, and memory has an end.

## Relevant Rust implementation

`src/json_lines.rs`. The probing threads send their samples over a channel without a limit. The
main thread collects them, sorts the latencies of a second for its median, makes the line with
`serde_json` and writes it. When the reader stops, the main thread stops in the write, and the
channel grows for as long as the run lasts. When the reader goes away (`head`), the run ends with
status 0.

## Blood-native alternatives

**Who makes the lines:**

1. **A thread of its own**, which gets the samples through a channel. No work in the probing
   thread but one send for each sample or each turn. But the samples of a run then wait in a
   queue that has to be bounded as well, and a thread cannot be simulated, so what happens between
   the two could not be tested on the simulated clock.
2. **The probing thread, a line at once.** Simple, and for 256 endpoints a pause of a
   millisecond or so at the worst moment, when a second has just ended everywhere.
3. **The probing thread, in parts.**

**What to do when the lines are not read:**

1. Keep them without a limit, as the reference does.
2. Leave lines out, and say so. A program that reads the lines would have to look for gaps.
3. Stop probing until there is room. Then the schedule would depend on the reader, and the
   seconds of the pause would be missing.
4. Keep as much as a reader who pauses can need, and end the run when that is full.

## Selected approach

**The lines are made in the probing thread, in parts** (`src/second_log.blood`). After every turn
of the reactor, `step` adds at most 16 endpoints to the line, each as soon as its own second is
complete, and the reactor does not sleep while there is more to add. The latencies of a second are
kept in order as they arrive (`src/history.blood`), so the median is there without sorting.

**The object is written by the derive of `std.json`**, which makes the reference's line byte for
byte, with the key that is absent without an export and `null` with one.

**A writer thread writes the lines** through the queue of standard output, as it does the
summary. For lines that queue has room for 256 MiB, in at most 65,536 lines. When it is full the
run ends with status 1 and a sentence. Every line before that is whole and in order, and the
program waits for its reader to take them, as it does for the reader of a summary.

**A reader that has gone** ends the run with status 0, as in the reference. The writer thread
ends at its first failed write, and the run looks for that after every turn.

## Reasoning

Alternative 3 keeps one thread as the owner of everything that is measured, and the whole of it
runs on the simulated clock in the tests, down to the moment at which a line is queued.

256 MiB is 18 hours of lines for one endpoint and some 40 minutes for 256. Somebody who leaves a
pager open for longer than that gets what was measured until then and is told why there is no
more. Memory without a bound would end in the system killing the program, and then the lines that
wait are lost with it.

## Tradeoffs

The probing thread has one more thing to do. For 16 endpoints it is some tens of microseconds a
step.

A reader that stops for long ends the run, where the reference goes on until memory runs out.

## Evidence

`second_log_tests.blood` has the reference's own cases and lines, `history_tests.blood` the figures
of each second, and `headless_tests.blood` whole runs, with a reader that stops and one that goes.
`scripts/compare-json.py` runs both programs at the same time and compares their lines but for the
latencies, in seven runs and in the ways to end. The results are in
[validation-b3.md](../validation-b3.md).

## Known limitations

The seconds that wait for an outcome are kept with all their latencies, 8 bytes each. At an
interval of 1 ms and a timeout of a minute that can be a megabyte for each endpoint. It is
bounded by the timeout and is not part of the budget of [0014](0014-resource-policy.md).

## Conditions to revisit

The owner prefers another end for a run that nobody reads, or a longer pause. Or a measurement
shows the steps in the lateness of the sends.
