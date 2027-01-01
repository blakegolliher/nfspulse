# nfspulse in Blood (experimental)

An experimental implementation of nfspulse in the [Blood](https://github.com/anomalyco/blood)
programming language. The product is the one in the root of this repository: it probes NFS
servers with harmless requests and reports the latency of each. The aim here is to keep that
product exactly as it is (its command line, its protocol behaviour, the meaning of every
number it reports) and to reconsider how it is built, using what Blood offers.

The Rust program in the repository root is the reference. Nothing in this directory changes
it, and nothing here is built into it.

## Status

**Phase A1 of the road to a beta is done and waits for the independent review: a working
NULL probe of several endpoints.** Milestones 0 and 1 (the research and a first slice with
one endpoint) and phase A0 (the reviewer's questions about that slice) came before it; the
review has accepted A0 for progression. This is not a complete nfspulse, and nothing here
is released.

What the program built here does today:

- parses the whole command line of the reference, and prints the same help, version and error
  text for it (all but three of the compared command lines are byte-identical; the three are
  listed in [docs/compatibility.md](docs/compatibility.md));
- resolves every target to its addresses and probes **each of them** with NFSv3 NULL calls
  over one TCP connection, on an absolute schedule, with calls allowed to overlap, each
  matched to its reply by XID, each lost at its deadline;
- runs all endpoints in **one reactor on one thread**, where the reference has two threads
  for each endpoint, and keeps them independent: a server that is silent, gone, slow to
  connect or sending rubbish costs its own probes and nobody else's;
- reconnects after a lost connection as the reference does (after 250 ms, then ever more
  slowly up to five seconds), and says what happened on standard error in the reference's
  words;
- refuses, before it sends anything, a run whose calls in flight could need more than a
  gibibyte in the worst case ([docs/capacity.md](docs/capacity.md));
- prints a summary in the reference's layout, a table for each endpoint, when a counted run
  (`--count N`) ends.

What was measured against the reference on loopback, all of it provisional since the
development machine has two processors that the client shares with the fake servers
([docs/validation-a1.md](docs/validation-a1.md)): the two programs count the same probes
and losses beside failing servers; this build used less processor time and less memory in
each of 52 settings; neither program missed or delayed a slot at 10,000 probes a second or
fewer; and at 32,000 a second the one thread fell behind its timetables in most runs where
the reference's threads mostly did not, unless it had a processor to itself. That last
finding keeps the decision for one reactor open until it is measured on a better machine
([docs/decisions/0008](docs/decisions/0008-concurrency-model.md)). No claim about
performance is made from any of it.

What it refuses, in words that name the phase the feature comes with: `--export`,
`--mount-port`, `--reserved-port`, `--json`, and a run without `--count` (the terminal UI).
It has no handshake probe yet, so it shows no layers, and it does not yet set
`TCP_USER_TIMEOUT`. [docs/milestones.md](docs/milestones.md) has the plan and what each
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
scripts/mutation-check.py            # every planted defect is caught by a failing test (about fifty minutes)
scripts/validate.sh                  # all of the above except the mutation check, with logs in build/validation/
scripts/measure-reactor.py           # both programs against 1 to 100 servers on loopback: every slot checked,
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
| `nfs3.blood` | the NFSv3 NULL procedure (RFC 1813) |
| `schedule.blood` | the timetable: when each probe is due, as absolute times |
| `flights.blood` | the calls that are in flight, found by XID in constant time |
| `prober.blood` | what a probe's outcome is and when a send is late; one connection probed alone, for the tests |
| `endpoint.blood` | everything that belongs to one endpoint, as a state machine that never waits: timetable, connection, assembler, ledger, XIDs, back-off |
| `reactor.blood` | one poller and one thread for all endpoints: bounded work for each in every turn, one wait |
| `capacity.blood` | what a run can need in memory at the worst, and the budget it is checked against |
| `options.blood` | the command line |
| `summary.blood` | the counts, percentiles and text of the summary |
| `headless.blood` | a counted run: resolve, check the limits, connect, turn the reactor, print |
| `main.blood` | the entry point and the exit status |
| `bench.blood` | a second entry point for measurements: the run, and what it counted and allocated |
| `reference_vectors_tests.blood` | generated: what the reference's RPC code does with 439 inputs |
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
- [docs/capacity.md](docs/capacity.md): what a run needs in memory, by endpoints, interval
  and timeout, calculated and measured.
- [docs/decisions/](docs/decisions/): one record for each architectural decision.
- [AGENTS.md](AGENTS.md): the rules for anyone, human or not, who changes this directory.

## Rules of the experiment

This branch is not merged into `main`, nothing is released from it, and nothing is submitted
to a package index, without the project owner's approval. Work stops at the end of each
phase for an independent review, and the next phase begins when the owner says so.
