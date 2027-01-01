# 0001. Blood 0.0.28, pinned

State: accepted. Confirmed by the project owner for the road to a beta: 0.0.28 stays unless a
blocker is demonstrated ([0012](0012-owner-decisions-for-beta.md), decision 6).

## Problem

Blood is pre-alpha and releases often. The project needs one exact compiler version, so that
"it builds" and "the tests pass" mean the same thing for the implementer, the reviewer and
the project owner, and so that every fact in [blood-idioms.md](../blood-idioms.md) is a fact
about a known compiler.

## Relevant Rust implementation

The reference states `rust-version = "1.88"` and edition 2024 in `Cargo.toml`, and pins every
dependency in `Cargo.lock`. Its release is built with `--locked`.

## Blood-native alternatives

1. **0.0.28**, the version the project brief names, and the one installed when the work
   began.
2. **0.0.29**, released on the day milestone 1 was finished.
3. **Follow the newest release**, upgrading whenever one appears.

## Selected approach

Blood 0.0.28: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`, upstream tag `v0.0.28`,
commit `c3b7430d145ebedb7248e0b92a86780d14c8c211`.

- `package.blood` names the toolchain (`toolchain: "0.0.28"`).
- `scripts/build.sh` compares `blood --version` with the pin and refuses another version.
- The product uses the standard library only, which ships with the compiler, so there is no
  package to pin beyond the compiler itself.
- The experiments that use first-party packages (`terminal`, `ansi`, `ui.tokens`) lock them
  by commit and BLAKE3 hash in `experiments/term/package.lock`.

## Reasoning

The brief asks to start with 0.0.28 "if available and appropriate". It was both. Every
library call in the code was looked up in, and compiled by, this version; moving to 0.0.29 in
the middle of a milestone would have put all of that in doubt for no gain that the milestone
needed.

## Tradeoffs

Fixes and features of 0.0.29 are not used. The findings in `blood-idioms.md` may already be
out of date for the newest compiler.

## Evidence

`blood --version` on the development machine; the lock file of the experiments; the
validation record of milestone 1, which was produced with this version.

## Known limitations

Whether the compiler itself enforces the `toolchain` field of the manifest was not tested;
the build script does the enforcing. The toolchain is installed in the user's home directory
(`~/.blood/toolchains/v0.0.28`), not inside the repository.

## Conditions to revisit

Between milestones, never inside one. Upgrade when a later version has something a milestone
needs (for instance a socket-option call, see 0009), and at the latest before the performance
and deployment work of milestone 6. An upgrade is accepted when the whole suite, the mutation
check and both comparisons with the reference pass again.
