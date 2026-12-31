# Rules for working in `experimental/blood`

For anyone, human or agent, who changes this directory. The project brief is the authority;
this file is the short form to keep at hand.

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
  capability, the alternatives, and a test of the boundary. The product has none today.
- Tests sit beside the code as `*_tests.blood`, in the namespace of the file they test.
- Order of priorities: correctness, measurement integrity, idiomatic Blood, simplicity,
  testability, performance, maintainability.
- No unbounded queue or buffer. No allocation hidden in the path between the clock readings of
  a probe. No error swallowed without a sentence saying why that is right.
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
  should fail. The runner does not stop a test that does not end.
- After a change, run `scripts/mutation-check.py` for the files you touched. A defect that
  survives is a missing test.

## Commands

```sh
scripts/build.sh                   # check and build -> build/nfspulse
scripts/test.sh                    # all tests, then the property tests on 200 more seeds
blood test src/prober_tests.blood  # the tests of one file
scripts/build-reference.sh         # the Rust reference and the harness, into this directory
scripts/check-reference-vectors.sh
scripts/compare-cli.py
scripts/compare-probe.py           # on an idle machine: it compares times
scripts/mutation-check.py [NAME]   # all planted defects, or those in files matching NAME
```

`blood` must be on the path: `export PATH="$HOME/.blood/bin:$PATH"`.

## At the end of a milestone

Run all Blood tests, the Rust baseline tests, and the comparisons. Record the exact commands
and their results in `docs/validation-mN.md`. Read the whole diff for changes that do not
belong. Commit, push the `experimental/blood` branch, write the handoff report, and **stop**:
the next milestone begins after the independent review, not before.
