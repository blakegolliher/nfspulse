# nfspulse in Blood (experimental)

An experimental implementation of nfspulse in the [Blood](https://github.com/anomalyco/blood)
programming language. The product is the one in the root of this repository: it probes NFS
servers with harmless requests and reports the latency of each. The aim here is to keep that
product exactly as it is (its command line, its protocol behaviour, the meaning of every
number it reports) and to reconsider how it is built, using what Blood offers.

The Rust program in the repository root is the reference. Nothing in this directory changes
it, and nothing here is built into it.

## Status

**The feasibility research and a first vertical slice are done (milestones 0 and 1). They
have not yet passed the independent review.** Phase A0 of the road to a beta went back over
that slice with the reviewer's questions; [docs/validation-a0.md](docs/validation-a0.md) has
what it found. This is not a complete nfspulse, and nothing here is released.

What the program built here does today:

- parses the whole command line of the reference, and prints the same help, version and error
  text for it (33 of 36 compared command lines are byte-identical; the three others are listed
  in [docs/compatibility.md](docs/compatibility.md));
- probes **one** endpoint with NFSv3 NULL calls over **one** TCP connection, on an absolute
  schedule, with calls allowed to overlap, each matched to its reply by XID, each lost at its
  deadline;
- prints a summary in the reference's layout when a counted run (`--count N`) ends.

What it refuses, in words that name the milestone the feature comes with: `--export`,
`--mount-port`, `--reserved-port`, `--json`, a run without `--count` (the terminal UI), more
than one target, and a name with more than one address. It has no handshake probe, so it shows
no layers, and it does not reconnect after a lost connection.
[docs/milestones.md](docs/milestones.md) has the plan and what each milestone has shown;
[docs/compatibility.md](docs/compatibility.md) has the full list, feature by feature.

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
scripts/build.sh                 # the Blood program          -> build/nfspulse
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
scripts/mutation-check.py            # every planted defect is caught by a failing test (about 20 minutes)
scripts/validate.sh                  # all of the above except the mutation check, with logs in build/validation/
```

Everything is built inside this directory (`build/`, `harness/target/`), never into the Rust
project's `target`. The program is called `nfspulse`, like the reference, and lives at
`build/nfspulse`.

```sh
build/nfspulse --count 100 --interval 10 192.0.2.7
```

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
| `prober.blood` | the probe loop of one connection: send when due, match replies, expire at deadlines |
| `options.blood` | the command line |
| `summary.blood` | the counts, percentiles and text of the summary |
| `headless.blood` | a counted run: resolve, connect, probe, print |
| `main.blood` | the entry point and the exit status |
| `reference_vectors_tests.blood` | generated: what the reference's RPC code does with 439 inputs |
| `watch_tests.blood` | for the tests only: a watchdog that fails a test whose loop waits without the simulated clock moving |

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
- [docs/decisions/](docs/decisions/): one record for each architectural decision.
- [AGENTS.md](AGENTS.md): the rules for anyone, human or not, who changes this directory.

## Rules of the experiment

This branch is not merged into `main`, nothing is released from it, and nothing is submitted
to a package index, without the project owner's approval. Work stops at the end of each
phase for an independent review, and the next phase begins when the owner says so.
