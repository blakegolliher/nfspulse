# Rules for working in `experimental/blood`

For anyone, human or agent, who changes this directory. The project briefs are the authority;
this file is the short form to keep at hand.

There are three roles. The implementation engineer writes the code and the tests. An
independent reviewer reviews each phase. The project owner approves every move to the next
phase, every departure from a recorded decision, every real server that is probed, and
everything that is published. The owner's decisions so far are in
[docs/decisions/0012](docs/decisions/0012-owner-decisions-for-beta.md).

## What this is

An experimental implementation of nfspulse in Blood. The Rust program in the repository root
is the reference: its behaviour is the specification. **Preserve the product. Reconsider the
implementation.** This is not a translation of the Rust source.

## Isolation: never

- change a Rust source file, a Rust test, `Cargo.toml`, `Cargo.lock`, or anything else outside
  `experimental/blood/`;
- build into the Rust project's `target` directory, or overwrite the Rust `nfspulse` program;
- add a dependency to the Rust project;
- merge this branch into `main`, tag it, publish a release, or submit to Bloodfolio, without
  the project owner's approval;
- stage `start.md` (the owner's untracked notes in the repository root). Stage by explicit
  path; never `git add -A`.

The repository is public. Keep the names, addresses and export paths of real servers out of
files and commit messages; use the documentation ranges (`192.0.2.0/24`, `2001:db8::/32`,
`example`). Commit messages carry no attribution to tools.

## Measurement integrity: never

- replace the absolute schedule with a loop that sleeps after each reply;
- send one request at a time where the reference lets requests overlap;
- introduce coordinated omission;
- record a missing measurement as zero;
- let a late reply change the outcome of a probe whose deadline has passed;
- drop a scheduled probe silently. Every scheduled probe gets exactly one outcome: answered,
  lost, or error reply;
- change the JSON schema, the command line, or what any reported number means, without the
  owner's approval.

The program never mounts a filesystem and never sends an NFS procedure that writes.

## Blood

- The toolchain is pinned: Blood 0.0.28. Do not move it without a decision record.
- **Never invent syntax or a library call.** Look it up in the pinned toolchain
  (`~/.blood/toolchains/v0.0.28/share/skill/std.sig`, `share/guide/*.md`, `blood show NAME`),
  and where the documents and the compiler disagree, settle it with a minimal test and write
  the finding into `docs/blood-idioms.md`.
- No FFI and no foreign dependency without a decision record that shows the missing native
  capability, the alternatives, and a test of the boundary. The product has one foreign call:
  `setsockopt` for `TCP_USER_TIMEOUT`, in `sockopt.blood`, and nothing else names
  `std.os.Libc` ([docs/decisions/0009](docs/decisions/0009-tcp-user-timeout.md)).
- Tests sit beside the code as `*_tests.blood`, in the namespace of the file they test.
- Order of priorities: correctness, measurement integrity, idiomatic Blood, simplicity,
  testability, performance, maintainability.
- No unbounded queue or buffer. No allocation hidden in the path between the clock readings of
  a probe. No error swallowed without a sentence saying why that is right.
- Nothing in the reactor waits but its one wait. An endpoint's step does a bounded amount of
  work and returns (`SENDS_PER_TURN`, `SLOTS_PER_TURN`, `SETTLES_PER_TURN`, `READ_MAX` in
  `endpoint.blood`, `SLOTS_PER_TURN` in `handshake.blood`), and a failure of one endpoint
  never leaves that endpoint. A new step needs a bound and a test of it with a neighbour that
  must not notice. Work that moves or copies in proportion to what is in flight has no bound.
- The simulated clock stands still while the program computes. A test that is about how much
  work a turn does must charge the clock for it (`play_at_a_cost` in
  `reactor_a2_tests.blood`), or it passes whatever the program does.
- No request is written without a clock reading of its own just before it, and none when its
  slot is further behind by that reading than the timeout. A slot refused there uses no XID.
- The reactor's one wait always has a time limit, and it is what paces the loop. Whatever an
  endpoint or its handshake probe can be waiting for (a slot, a deadline, an attempt to
  connect, and whatever a later phase adds) must show in its `wake_ns`.
- A file handle, a user name and everything else that a server sends is data of a length that is
  checked before it is used, and text from outside (a name on the command line, a server's words) is
  never written to a terminal as it came.
- A fault of the loop itself is `nfspulse.reactor.Failure`, ends the run with status 3, and is
  never told as lost probes ([docs/decisions/0016](docs/decisions/0016-engine-failure.md)).
- The thread that probes writes to no stream and waits for no writer. Text goes to an
  `Outbox`. A note may be left out and is counted; a result may not, and its caller must
  handle `false`.
- The end of a run has one moment at which it is over, or none (`Shutdown` in `headless.blood`,
  [docs/decisions/0015](docs/decisions/0015-output-isolation.md)). Whatever waits for a stream
  asks that moment how long it may. No wait gets a time of its own, and every wait hears the
  signals. Which ends have such a moment is the owner's decision.
- An endpoint makes at most one attempt to connect for its handshakes in a turn, also when
  attempts end at once. What an attempt shows later than the time allowed is a loss, however
  it ended.
- A figure for memory says which of three it is: retained, transient peak, or resident
  ([docs/capacity.md](docs/capacity.md)). The budget is held against the peak.
- Nothing that a run keeps may grow with its length, and a sum of times must not be able to
  overflow.
- A change to what an endpoint can hold in flight changes `capacity.blood` and
  `scripts/ring-bound-search.py` with it
  ([docs/decisions/0014](docs/decisions/0014-resource-policy.md)).
- Comments say why, not what.

## Tests

- Write the test first. Take the expected values from an RFC, from the reference's observed
  output, or from a calculation made independently of the code; a test that restates the
  implementation proves nothing.
- A finding from review gets a failing test before it gets a fix.
- Do not weaken a test to make code pass. If a test was wrong, say why in the commit message.
- Time-dependent logic is tested on the simulated clock and network (`std.sim`), without real
  sleeps and without a real network.
- Every loop in a test must have a bound that depends neither on luck nor on the code under
  test. When a property test fails, the runner looks for a simpler failing input and tries
  other tapes, so a generator that only stops on a lucky number never stops; and a loop that
  runs "until the schedule is finished" runs for ever when the schedule is wrong, where it
  should fail. The runner does not stop a property test that does not end.
- A test that runs the program on the simulated host provides the watchdog above it
  (`nfspulse.watch.WatchedPoll` and `WatchedClock`; see `World` in `prober_tests.blood`). A
  loop that waits without the clock moving then fails its test in seconds. A whole run of the
  program has `WatchedOutput` as well, which stops one that writes without end.
- A test of several endpoints turns the reactor itself (`run` in `reactor_tests.blood`),
  which stops a reactor that makes three turns in a row without moving the clock, giving a
  probe its outcome or moving a byte. All three are measured outside the reactor, and what
  happens to a connection does not count. That limit is not to be raised: a reactor of many
  endpoints makes hundreds of turns at one instant, and each of them has something to show.
  The same helper stops a run that moves more bytes than its probes account for; a test that
  says how many turns a backlog takes sets `most_turns_at_once`.
- A test with a faulty endpoint has a healthy one beside it, and compares the healthy one's
  samples and the times its calls reached the server with a run in which the neighbour is
  healthy too.
- To make the simulated host misbehave at one moment (a slow read, a write taken in part, a
  late wake-up), wrap the service in a test layer. Do not add a switch to the program for
  the test's sake.
- On the simulated host no time passes between two clock readings unless a wait, a sleep or
  a test layer makes it pass. A real host can hold the program up anywhere. Before you
  conclude that something cannot happen, ask whether a stall between two particular lines
  would make it happen, and write the layer that puts one there.
- A test that looks at one detail of a run also checks that the run did what it was for: that
  the connections were made and the probes answered. The simulated network refuses what it does
  not know, such as a source port, and a test of the source ports passed for that reason while
  every attempt to connect failed.
- A whole run of the program with an export is tested with `run_against` in
  `headless_tests.blood`. Its servers (`nfspulse.host.attended`) act whenever the program waits.
- `Outbox.direct` and `Outbox.held` are for tests only, as are the functions at the end of
  `reactor_tests.blood`'s farm section, which exist because a private method is for its file
  alone and `reactor_a2_tests.blood` needs them.
- What threads, pipes and real signals do is not simulated. It is tested on the built program
  by `scripts/output-and-signals.py`; a change to `outbox.blood` or to how a run ends needs
  that script as well as the package's tests.
- After a change, run `scripts/mutation-check.py` for the files you touched. A defect that
  survives is a missing test. A defect whose verdict is `HUNG` was caught by a time limit
  and not by a test, and counts as not caught.
- A tolerance of `scripts/compare-probe.py` is changed together with its self-test
  (`--self-test`), which shows what the checks can still see.

## Commands

```sh
scripts/build.sh                   # check and build -> build/nfspulse
scripts/test.sh                    # all tests, then the property tests on 200 more seeds
blood test src/prober_tests.blood  # the tests of one file
scripts/build-reference.sh         # the Rust reference and the harness, into this directory
scripts/check-reference-vectors.sh
scripts/compare-cli.py
scripts/compare-probe.py           # it compares times; add --strict on an idle machine
scripts/compare-probe.py --self-test
scripts/ring-bound-search.py       # the ledger's size limit, over every placement of stalls
scripts/compare-json.py           # the JSON lines of both programs at the same time, and how such a run ends
scripts/output-and-signals.py      # the program with readers that stop, are slow or gone, and real signals
scripts/privileged-ports.py        # a port mapper at port 111 and source ports below 1024, in a network of its own
scripts/mutation-check.py [NAME]   # all planted defects, or those in files matching NAME
scripts/mutation-check.py --named TEXT   # the planted defects whose name contains TEXT
scripts/validate.sh                # the correctness suite: everything above except the mutation check
scripts/validate-performance.sh    # the strict timing suite, for a host with four processors that does nothing else
scripts/qualification.py --check   # whether this host can decide a performance run: status 0, or 3 with the reasons
scripts/soak.py --minutes 60       # an hour without an end: memory, open files, threads, every slot
scripts/platform-check.sh          # build and test in containers of the three systems of the beta (podman)
scripts/user-timeout-behaviour.py  # a server that vanishes behind a firewall rule on loopback (root)
scripts/measure-reactor.py         # many servers on loopback: slots checked, lateness, CPU, memory
scripts/measure-reactor.py --pin   # the same with a processor for the client alone
scripts/measure-reactor.py --split K   # each program as K processes that share out the endpoints
```

There are two suites. The correctness suite must pass on any machine, however busy. The
performance suite keeps the strict limits, such as 5 ms for a quick reply, and is PENDING on
a host that cannot decide them: fewer than four processors for this process, or other work,
before the run or during it. Pending is not passed, and a limit is not changed because a busy
machine missed it. Its exit status is the result: 0 qualified, 1 failed or not measured, 3
pending. Every script around it passes that on
([docs/decisions/0019](docs/decisions/0019-performance-verdict.md)). A figure that is missing is
`None` and a failure, and never 0. A change to a criterion, to the rules for a host or to how
results are combined gets a case in the self-tests first.

The measurements say something only on a machine that does nothing else, and the script
marks the runs during which other programs took processor time. Do not run tests, builds
or the mutation check beside it, nor beside the soak.

`blood` must be on the path: `export PATH="$HOME/.blood/bin:$PATH"`.

## At the end of a phase

Run all Blood tests, the Rust baseline tests, the comparisons, the whole mutation check and a
soak of an hour, on sources that do not change any more.
Record the exact commands and their results in `docs/validation-<phase>.md`, with what
failed and what was not run. Bring `docs/compatibility.md`, `docs/risk-register.md` and
`docs/milestones.md` up to date. Read the whole diff for changes that do not belong, and
check that nothing outside this directory changed. Commit, push the `experimental/blood`
branch, and write the handoff report with the commit and a comparison link against the
commit of the phase before.

Until 2027-01-01 the rule was then to stop until the independent review was done. The owner has
lifted it for phase B1 and the phases after it
([decision 15](docs/decisions/0012-owner-decisions-for-beta.md)): the next phase begins once the
one before is pushed and reported. A finding from a review that arrives meanwhile comes first,
before new work is put on top of what it is about.

No probe is sent to a real NFS server until the owner has named the endpoint and authorized
it. One server and one export are ([decision 16](docs/decisions/0012-owner-decisions-for-beta.md)),
for probes at the default interval or slower; their names stay out of this repository. No failure is injected into real storage without a separate approval.
