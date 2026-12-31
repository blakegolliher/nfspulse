# 0002. Layout of this directory and isolation from the Rust project

State: accepted.

## Problem

The experiment must live in the same repository as the reference without changing it: not
its sources, its tests, its dependencies, its lock file, its build output or its released
program. Both must build and test independently. And the layout should be Blood's, not
Cargo's with the file endings changed.

## Relevant Rust implementation

A single crate in the repository root: `src/`, `tests/` (one end-to-end suite with a fake NFS
server under `tests/support/`), `packaging/`, build output in `target/`.

## Blood-native alternatives

1. The layout the brief sketches: `src/`, `tests/`, `fixtures/`, `benchmarks/`, `scripts/`,
   `docs/`. The brief calls it illustrative.
2. Blood's convention: one package with `package.blood`; the tests of a file beside it as
   `*_tests.blood` in the same namespace.

## Selected approach

Everything is under `experimental/blood/` on the branch `experimental/blood`:

- `package.blood` and `src/`: the product, with tests beside the code (alternative 2).
- `experiments/`: the disposable programs of milestone 0, as packages of their own, so that
  nothing experimental (the foreign-call service, the terminal package) can reach the
  product.
- `harness/`: a Rust crate that builds the oracle side of the comparisons from the
  reference's own code. An empty `[workspace]` table in its `Cargo.toml` detaches it from any
  manifest above it; it has its own `Cargo.lock` (the reference's, plus its own entry) and
  its own `target/`.
- `scripts/`: build, test and comparison. The reference is built with
  `cargo build --release --locked --offline --target-dir experimental/blood/build/reference`,
  so its output lands in this directory and the root's `target/` is never written.
- `build/`: all output, ignored by git. The Blood program is `build/nfspulse`.
- `docs/`: as the brief lists them.

There is no `tests/` and no `fixtures/` directory: expected values are written in the tests
that use them, and the one generated fixture (`src/reference_vectors_tests.blood`) is itself
a test file. There is no `benchmarks/` yet; milestone 6 adds it.

## Reasoning

Tests in the namespace of the code they test can reach private items, so nothing is made
public for the sake of a test. That is why Blood puts them there, and a separate `tests/`
tree would give it up. Keeping the experiments and the Rust harness as packages of their own
makes the product's manifest an honest statement of what the product needs: the standard
library, and no foreign code.

## Tradeoffs

There is Rust code inside the Blood directory. It is the reference's code made runnable (its
fake server included by path, its RPC functions called as a library), and the comparisons
need an oracle that is the reference and not a second implementation of it.

## Evidence

`git status` on the branch shows changes under `experimental/` only. The reference built from
this directory reports `nfspulse 0.1.1`, and the root's `target/` keeps its old contents.

## Known limitations

The harness depends on two things in the reference: the path `tests/support/fake_nfs_server.rs`
and the public items of `nfspulse::rpc`. If the reference moves either, the harness stops
building. That is a loud failure, and it only concerns the comparisons.

## Conditions to revisit

If the project owner decides the Blood implementation should become a repository of its own;
or when milestone 6 needs benchmarks and packaging.
