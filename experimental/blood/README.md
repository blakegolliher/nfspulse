# nfspulse in Blood (experimental)

An experimental implementation of nfspulse in the [Blood](https://github.com/anomalyco/blood)
programming language. The product is the one in the root of this repository: it probes NFS
servers with harmless requests and reports the latency of each. The aim here is to keep that
product exactly as it is (its command line, its protocol behaviour, the meaning of every
number it reports) and to reconsider how it is built, using what Blood offers.

The Rust program in the repository root is the reference. Nothing in this directory changes
it, and nothing here is built into it.

## Status

**Phases B1 to B3 of the road to a beta are done: the metadata path, statistics over time, and JSON
lines.** The complete probe engine (phase A2, with the corrections of its review, A2.1) came before
them, and before that milestones 0 and 1, phase A0 and phase A1. They have been tried for some
seconds at a time on one real NFS server, in a lab. This is not a complete nfspulse, and nothing
here is released.

What the program built here does today:

- parses the whole command line of the reference, and prints the same help, version and error
  text for it (all but three of the compared command lines are byte-identical; the three are
  listed in [docs/compatibility.md](docs/compatibility.md));
- resolves every target to its addresses and probes **each of them** with NFSv3 NULL calls
  over one TCP connection, on an absolute schedule, with calls allowed to overlap, each
  matched to its reply by XID, each lost at its deadline;
- opens a TCP connection to each of them once a second and times the **handshake**, and from
  the two shows how much of the latency is the network's and how much the server's RPC layer;
- with `--export`, fetches the file handle of the export's root from the port mapper and the
  MOUNT service, mounts nothing, and sends **GETATTR** calls beside the NULL calls, which shows
  the time in the server's metadata path; with `--reserved-port`, calls from a port below 1024;
- runs all endpoints in **one reactor on one thread**, where the reference has two threads
  for each endpoint, and keeps them independent: a server that is silent, gone, slow to
  connect or sending rubbish costs its own probes and nobody else's;
- reconnects after a lost connection as the reference does (after 250 ms, then ever more
  slowly up to five seconds), and says what happened on standard error in the reference's
  words; gives up a connection whose server has vanished (`TCP_USER_TIMEOUT`);
- runs **without an end** when `--count` is not given and its output is not a terminal, in
  memory that does not grow with the run, until SIGINT, SIGTERM or SIGHUP;
- prints a summary in the reference's layout, a table for each endpoint, when a run ends;
- with `--json`, writes a line for each second, with every endpoint in it, instead of the summary, as soon as
  every probe of that second has an outcome;
- goes on probing whatever the readers of its output do: a pipe that nobody reads holds up no
  probe. After a counted run it waits for the reader of its summary for as long as that takes,
  so a pager is fine. Ctrl-C gives the reader five seconds more, and a second one ends the
  program at once;
- refuses, before it sends anything, a run whose calls in flight could need more than a
  gibibyte in the worst case, or that needs more open files than it may have
  ([docs/capacity.md](docs/capacity.md));
- ends with a status of its own, 3, if its own probing loop fails, and never reports that as
  a failure of the servers.

**Its performance is not qualified.** That takes a host with four processors or more that does
nothing else, and there is none. What was measured on the development machine, which has
two processors and shares them with the fake servers, is in
[docs/validation-a2.md](docs/validation-a2.md) and [docs/validation-a1.md](docs/validation-a1.md),
with what it can and cannot say. The decision for one reactor stays provisional until then
([docs/decisions/0008](docs/decisions/0008-concurrency-model.md)). No claim about performance
is made.

What it refuses, in words that name the phase the feature comes with: a run without `--count`
on a terminal (the terminal UI). [docs/milestones.md](docs/milestones.md) has the plan and what each
step has shown; [docs/compatibility.md](docs/compatibility.md) has the full list, feature
by feature.

## What is pinned

| What | Version |
| --- | --- |
| Rust reference | commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1) |
| Blood compiler | 0.0.28: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`, upstream tag `v0.0.28`, commit `c3b7430d145ebedb7248e0b92a86780d14c8c211` |
| Blood packages in the product | none beyond the standard library that ships with the compiler |
| Blood packages in the experiments | `terminal`, `ansi`, `ui.tokens`, locked by commit and hash in `experiments/term/package.lock` |
| Rust, for the reference and the test harness | 1.95.0, with the reference's own `Cargo.lock` |

`package.blood` names the toolchain, and `scripts/build.sh` refuses any other version. Blood
is pre-alpha and changes quickly: 0.0.29 came out on the day this was written and has not been
adopted. [docs/decisions/0001-toolchain.md](docs/decisions/0001-toolchain.md) says why.

## Building and testing

Blood 0.0.28 must be installed (see the upstream repository) with `blood` in `~/.blood/bin`.
All commands run from this directory.

```sh
scripts/build.sh                 # the Blood program          -> build/nfspulse, and build/nfspulse-bench
scripts/test.sh                  # every Blood test, then the property tests on 200 more seeds
```

The comparisons with the reference need a Rust toolchain as well:

```sh
scripts/build-reference.sh           # the reference -> build/reference/release/nfspulse, and the harness
scripts/check-reference-vectors.sh   # the generated protocol vectors are current
scripts/compare-cli.py               # help, version and error text, byte for byte
scripts/compare-probe.py             # both programs against the reference's fake NFS server
scripts/compare-probe.py --strict    # the same with the sharper timing checks, for an idle machine
scripts/compare-probe.py --self-test # the comparison's timing checks, tried on made-up defects
scripts/ring-bound-search.py         # the ledger's size limit, searched over every placement of stalls
scripts/compare-json.py             # the JSON lines of both programs at the same time, and how such a run ends
scripts/output-and-signals.py        # the program with readers that stop, are slow or gone, and real signals
scripts/privileged-ports.py          # a port mapper at port 111 and source ports below 1024, in a network of its own
scripts/mutation-check.py            # every planted defect is caught by a failing test (over an hour)
scripts/validate.sh                  # the correctness suite: all of the above except the mutation check,
                                     # with logs in build/validation/. It must pass on any machine
scripts/validate-performance.sh      # the strict timing suite. Exit status 0: qualified; 1: failed or not
                                     # measured; 3: pending, because this host cannot decide it
scripts/soak.py                      # an hour of probing 140 endpoints: memory, open files, threads, every slot
scripts/platform-check.sh            # build and test in containers of Rocky Linux 9, Ubuntu 22.04 and 24.04
scripts/user-timeout-behaviour.py    # a server that vanishes behind a firewall rule on loopback (root)
scripts/measure-reactor.py           # both programs against 1 to 256 servers on loopback: every slot checked,
                                     # lateness, processor time and memory measured (a quarter of an hour, idle machine)
```

Everything is built inside this directory (`build/`, `harness/target/`), never into the Rust
project's `target`. The program is called `nfspulse`, like the reference, and lives at
`build/nfspulse`.

```sh
build/nfspulse --count 100 --interval 10 192.0.2.7 192.0.2.8 filer.example
```

`build/nfspulse-bench` is the same run with one more line on standard error: what the
reactor counted (turns, waits, events) and what the run allocated. It is for
`scripts/measure-reactor.py` and is no part of the product.

## Layout

```
package.blood    the Blood package: name, entry point, pinned toolchain
src/             the program; the tests of a file sit beside it as *_tests.blood
scripts/         build, test and comparison scripts
harness/         a small Rust crate: the reference's fake NFS server and RPC code as programs,
                 the oracle side of the differential tests
experiments/     disposable programs and tests from the feasibility research (milestone 0)
docs/            architecture, compatibility, idioms, risks, milestones, decisions
build/           build output (ignored by git)
```

`src/` in the order the data flows:

| File | What it is |
| --- | --- |
| `xdr.blood` | XDR primitives (RFC 4506) over the standard `Bytes` and `Reader` |
| `rpc.blood` | ONC RPC v2 (RFC 5531): call encoding, reply decoding, record marking, XIDs |
| `nfs3.blood` | the NFSv3 procedures NULL and GETATTR (RFC 1813) |
| `portmap.blood`, `mount.blood` | the port mapper's GETPORT (RFC 1833), and MNT and UMNT of MOUNT version 3 (RFC 1813) |
| `identity.blood` | who asks: the effective uid and gid, and the host name |
| `connection.blood` | opening an RPC connection, and the search for a source port below 1024 |
| `root_handle.blood` | fetching an export's file handle, as a state machine that never waits |
| `schedule.blood` | the timetable: when each probe is due, as absolute times |
| `flights.blood` | the calls that are in flight, found by XID in constant time |
| `prober.blood` | what a probe's outcome is and when a send is late; one connection probed alone, for the tests |
| `endpoint.blood` | everything that belongs to one endpoint, as a state machine that never waits: timetable, connection, assembler, ledger, XIDs, back-off |
| `handshake.blood` | the handshake probe of one endpoint, a state machine beside it |
| `sockopt.blood` | `TCP_USER_TIMEOUT`, the program's one foreign call |
| `reactor.blood` | one poller and one thread for all endpoints: bounded work for each in every turn, one wait |
| `capacity.blood` | what a run can need in memory at the worst, and the budget it is checked against |
| `options.blood` | the command line |
| `histogram.blood` | latencies counted in bounded memory, with the reference's percentiles |
| `layers.blood` | how much of a latency is the network's, the RPC layer's and the metadata path's |
| `summary.blood` | the counts and the text of the summary |
| `history.blood` | what was measured, second by second |
| `second_log.blood` | the lines of `--json` |
| `slowness.blood` | which endpoint is slow compared with the others |
| `outbox.blood` | a bounded queue and a writer thread for each output stream |
| `headless.blood` | a run without the terminal UI: resolve, check the limits, connect, turn the reactor, print; every way it ends |
| `main.blood` | the entry point and the exit status |
| `bench.blood` | a second entry point for measurements: the run, and what it counted and allocated |
| `reference_vectors_tests.blood` | generated: what the reference's RPC code does with 439 inputs |
| `export_vectors_tests.blood` | generated: the same for the port mapper, MOUNT and GETATTR |
| `statistics_vectors_tests.blood` | generated: what the reference's histogram says of 17 sets of latencies |
| `watch_tests.blood` | for the tests only: a watchdog that fails a test whose loop waits without the simulated clock moving, or whose reactor turns without doing anything |

## Documents

- [docs/architecture.md](docs/architecture.md): how the reference is built and why, which of
  its choices bind this implementation, and how this one is built.
- [docs/compatibility.md](docs/compatibility.md): every feature of the reference and its
  state here; every known difference.
- [docs/feasibility.md](docs/feasibility.md): what the experiments of milestone 0 showed, the
  package inventory, and the assessment of Linux as a platform.
- [docs/blood-idioms.md](docs/blood-idioms.md): how Blood is used here, and what the compiler
  taught us.
- [docs/risk-register.md](docs/risk-register.md): what may go wrong, and what would show it.
- [docs/milestones.md](docs/milestones.md): the plan, and the record of each milestone.
- [docs/validation-m1.md](docs/validation-m1.md): the commands that were run for milestones
  0 and 1 and what they printed.
- [docs/validation-a0.md](docs/validation-a0.md): phase A0: the review questions about the
  first slice, what was found for each, and the commands and results.
- [docs/validation-a1.md](docs/validation-a1.md): phase A1: the commands and results, the
  measurements against the reference, and what is still to be measured.
- [docs/validation-a2.md](docs/validation-a2.md): phase A2: the same, with the soak, the
  platforms, and every step that failed, was skipped or is pending.
- [docs/validation-b1.md](docs/validation-b1.md): phase B1: the same for the metadata path.
- [docs/validation-b3.md](docs/validation-b3.md): phases B2 and B3: statistics over time and JSON
  lines.
- [docs/capacity.md](docs/capacity.md): what a run needs in memory and open files, by
  endpoints, interval and timeout, calculated and measured.
- [docs/decisions/](docs/decisions/): one record for each architectural decision.
- [AGENTS.md](AGENTS.md): the rules for anyone, human or not, who changes this directory.

## Rules of the experiment

This branch is not merged into `main`, nothing is released from it, and nothing is submitted
to a package index, without the project owner's approval. Every phase is committed and
pushed for an independent review. Since 2027-01-01 the next phase begins without waiting for it,
by the owner's decision; what a review finds is corrected in the phase that is then under way.
