# 0015. Each output stream has a writer thread and a bounded queue

State: accepted by the implementer in phase A2.

## Problem

A write to standard output or standard error blocks for as long as its reader does not read:
a pipe that is full, a terminal stopped with Ctrl-S, a file on a server that has gone away.
Until phase A2 the thread that probes wrote the sentences about connections itself, so one
reader that stopped could stop the probing of every endpoint (R15 in the risk register). The
brief asks that the engine cannot be blocked by either stream, that buffers are bounded, that
what is left out is counted, that results are never dropped silently, and that the interface
serves the JSON lines and the terminal display later.

## Relevant Rust implementation

The main thread writes, and the probers are threads of their own, so a blocked write delays no
probe. But the samples go through an unbounded channel, which then grows for as long as the
reader is stuck, and the program cannot end while the main thread is in the write. Rust's
standard library ignores SIGPIPE, so a reader that has gone is an error and not a signal.

## Blood-native alternatives

1. **Write under the poller** when the descriptor is ready, from a buffer of bounded size.
   This was the proposal of phase A1. The experiment for this record found three things
   against it: epoll does not take a regular file; a descriptor must be made non-blocking,
   and that flag belongs to the open file and not to the process, so it changes the shell's
   terminal and the other programs of a pipeline; and a write to a file on a hung mount blocks
   whatever the flag says.
2. **A task of a structured scope** (`std.tasks`) fed by a bounded channel. The scope joins its
   tasks before it ends, which is the property one wants nearly everywhere. Here it is the
   fault: a task that is inside a blocked write cannot be cancelled, so the scope, and with it
   the run, could not end while a reader is stuck. That is the case all of this is for.
3. **A plain thread for each stream** (`std.sys.Thread`) fed by a bounded channel, which the
   end of the program may leave behind in its write.

## Selected approach

Alternative 3, `nfspulse.outbox`. An `Outbox` is one stream: a channel of at most 256 texts
and a thread that takes them out and writes them. The probing thread only ever calls
`try_send`, which takes the text or refuses it at once.

| What is offered | When the queue is full |
| --- | --- |
| A note (what happened to a connection) | It is left out and counted. The next note that finds room is preceded by `nfspulse: N notes were not shown here, because this output was not read fast enough`, and the end of the stream says so too when no such note came. The queue has a place of its own for that last line |
| Results (today: the summary; later: a JSON line) | `results` answers false and nothing was queued. The caller still has the text and must deliver it or fail for it. It is never left out |

The end of a run is bounded. Each writer gets five seconds (`GRACE_NS`) to write what is
queued. If it is still in its write then, the program says what was not delivered, if it still
can, and exits with the thread where it is. A second signal during the wait ends it at once.

| The end | Exit status |
| --- | --- |
| The summary was written, notes or no notes | 0 |
| The summary could not be written, or its reader did not take all of it within five seconds | 1, and a sentence on standard error |
| A second SIGINT or SIGTERM while waiting for a reader | 128 and the signal's number |

A reader that has gone is a failed write (`write_out_no_sigpipe`), never the end of the
program by SIGPIPE. After a failed write the thread goes on emptying the queue, so a dead
stream cannot fill it.

**For the phases to come.** JSON lines are results: one a second, offered to the same queue.
When `results` answers false for one, 256 seconds of lines are waiting for their reader, and
phase B3 has to decide between ending the run and something it can defend. The policy is
therefore a decision of that phase and the mechanism is here. The terminal display writes a
frame, of which only the newest matters; it can look at whether the queue is empty before it
draws the next.

## Reasoning

The thread is allowed to block, and nothing else is. That is the smallest arrangement in
which every kind of reader is harmless, and it changes no flag of a descriptor that other
programs share.

## Tradeoffs

- Two more threads, asleep nearly always, and a text is copied once into the queue.
- The structured concurrency of Blood is not used. It was evaluated, and alternative 2 says
  why it does not fit: what is needed here is the one thing a scope promises not to allow.
- Notes may be lost to a slow reader. They are diagnostics, every one is counted, and the
  summary has the figures whatever became of the notes.

## Evidence

- `experiments/outbox.blood`, and the three findings against alternative 1.
- The numbers add up to the last note because of a defect that the script found. At first the
  last line was only offered to the queue, and a queue is full at the end of a run exactly
  when notes are being left out: about 140 notes of 1,370 were then missing without a word, in
  two runs of four. A test in the package had written that down as intended.
- `src/outbox_tests.blood`, 13 tests: what the queue takes and refuses, the line about a gap
  (once, with the right number, before anything else), results refused whole, the writer
  thread with a stream that takes everything, one that has gone, and a system that starts no
  thread.
- `scripts/output-and-signals.py` on the built program, because a thread cannot be simulated:
  standard error not read, read slowly and gone; standard output not read, read in part, read
  slowly, gone and without room; both gone; told to stop while standard output is not read, once and twice.
  In every case the server that answers saw a call for every slot. In the slow case the notes
  that were shown and the numbers in the lines about gaps add up to the notes the program
  counted.

## Known limitations

- **A large summary read through a pager is cut off.** A pager such as `less` reads what it
  shows and then waits for its user. What it has not read has to fit into the pipe, 64 KiB on
  Linux. The summary has some 360 bytes for an endpoint, so from about 180 endpoints on the
  rest is lost five seconds after the end of the run, with status 1 and a sentence. Tried with
  256 endpoints and a reader that took one screen and then paused for 8 s: this program
  delivered 73,728 of 93,022 bytes, the reference all of them, since it waits. The way round it
  is to write the summary to a file. The limit itself is the brief's: a bounded end also when
  the consumer of the output does not respond. The alternative, for the owner to choose, is to
  wait without a limit when a run has ended by itself, and to apply the limit only after a
  signal.
- If both streams are stuck, the program waits for them one after the other, ten seconds in
  all. A summary that gets out during the second five still counts as not delivered.
- A sentence about the program itself, such as why the probing loop failed, is a note like the
  others. To a reader that is 256 lines behind it is counted and not shown. The exit status
  says it all the same.
- A thread of Blood 0.0.28 cannot be started under a service layer that has state or a
  parameter (`worker_violation`), so the writer itself is tested in the package only with the
  stateless layers of the standard library, and otherwise on real pipes.
- While it waits for the writers at the end, the program looks every millisecond whether they
  are done. That is at most five seconds for each stream.
- `Outbox.direct` and `Outbox.held` are public because tests of other files need them. They
  are marked as being for tests only.

## Conditions to revisit

If Blood's scopes learn to abandon a task, or if a stream needs more than one producer.
