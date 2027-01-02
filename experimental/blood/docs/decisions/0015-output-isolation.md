# 0015. Each output stream has a writer thread and a bounded queue

State: accepted by the implementer in phase A2. How long the end of a run may take was decided
by the project owner after the review of phase A2, and is in since phase A2.1.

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

**How long the end of a run may take** depends on why the run ended.

| The run | What the program does with its output |
| --- | --- |
| Ended by itself (`--count`) | Closes every probe socket and waits for the reader of the summary for as long as it takes. Signals are still heard |
| Was stopped by a first SIGINT, SIGTERM or SIGHUP, during the run or while the summary was being read | Has five seconds for everything that is left (`GRACE_NS`) |
| Gets a second signal | Ends at once |
| Ended because its probing loop failed, or because its signals could not be read | Has five seconds for everything that is left |

The five seconds are one moment on the monotonic clock for both streams together
(`Shutdown.give_up_ns`). It is set once, and nothing sets it again. They count from the end of
the run, or from the signal if that came later. Standard output is given up a quarter of a
second before that moment (`TELL_NS`), so that standard error can still say that the summary was
not delivered.

Standard error is never waited for without end. Once the summary is out, diagnostics that
nobody reads have five seconds, or what is left of the five that are running. They do not
change the exit status.

A failure to read the signals is said and not passed over. During a run it ends the run.
During the wait for a reader it starts the five seconds, since from then on nobody could stop
the program. Either way the status is 3.

| The end | Exit status |
| --- | --- |
| The summary was written, notes or no notes, whatever signal came first | 0 |
| The summary could not be written, or its reader did not take all of it in the time it had | 1, and a sentence on standard error |
| The probing loop failed, or the signals could not be read | 3, and a sentence on standard error |
| A second signal while waiting for a reader | 128 and the signal's number |

If several of these hold, the first that happened decides, except that a second signal always
gives its own status.

While it waits, the program looks at the writer after 1 ms, then after twice as long each
time, up to every 50 ms. A signal ends such a wait at once. So a long wait costs nearly
nothing, and no signal waits for a look.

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
- `src/headless_tests.blood`, seven tests of the end of a run on the simulated clock: the one
  moment for both streams, the first and the second signal, and signals that fail.
- `src/outbox_tests.blood`, 13 tests: what the queue takes and refuses, the line about a gap
  (once, with the right number, before anything else), results refused whole, the writer
  thread with a stream that takes everything, one that has gone, and a system that starts no
  thread.
- `scripts/output-and-signals.py` on the built program, because a thread cannot be simulated:
  standard error not read, read slowly and gone; standard output not read, read in part, read
  slowly, gone and without room; both gone; told to stop while standard output is not read, once and twice.
  For the policy of phase A2.1: a reader that pauses for 7.5 s and then gets the whole summary,
  one that takes 8 s over it, a signal and two signals while it is being read, both streams
  blocked at once with and without a signal, and a reader that goes away in the middle. Seven
  of these cases fail on the program of phase A2; one of them took ten seconds to end.
  In every case the server that answers saw a call for every slot. In the slow case the notes
  that were shown and the numbers in the lines about gaps add up to the notes the program
  counted.

## Known limitations

- **A counted run whose reader never comes back does not end by itself.** That is the owner's
  decision: results are worth waiting for, and a pager is a reader that takes its time. A
  script that must not hang sends a signal, and then the end is at most five seconds away. An
  unattended pipeline has to know this. Until phase A2.1 the limit applied to every run and
  cut off a summary of more than some 180 endpoints in a pager.
- A sentence about the program itself, such as why the probing loop failed, is a note like the
  others. To a reader that is 256 lines behind it is counted and not shown. The exit status
  says it all the same.
- A thread of Blood 0.0.28 cannot be started under a service layer that has state or a
  parameter (`worker_violation`), so the writer itself is tested in the package only with the
  stateless layers of the standard library, and otherwise on real pipes.
- The end of the writer is noticed up to 50 ms late when its reader was slow.
- `Outbox.direct` and `Outbox.held` are public because tests of other files need them. They
  are marked as being for tests only.

## Conditions to revisit

If Blood's scopes learn to abandon a task, or if a stream needs more than one producer.
