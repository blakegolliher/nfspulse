#!/usr/bin/env bash
# Builds the two Rust programs the comparisons need, both into this directory:
#
#   build/reference/release/nfspulse   the Rust reference, from the sources in the repository root
#   harness/target/release/fakenfs     the reference's fake NFS server as a program
#   harness/target/release/fakefarm    many of those servers in one program, each at its own
#                                      loopback address, for scripts/measure-reactor.py
#   harness/target/release/refvectors  the writer of src/reference_vectors_tests.blood
#   harness/target/release/statvectors the writer of src/statistics_vectors_tests.blood
#
# Nothing in the Rust project changes: its sources and lock file are read, and the output goes
# to target directories of this directory's own. `--locked` and `--offline` keep the build to
# the dependencies the reference already pins.
set -euo pipefail
cd "$(dirname "$0")/.."
here="$PWD"
root="$(cd ../.. && pwd)"

(cd "$root" && cargo build --release --locked --offline --target-dir "$here/build/reference")
(cd harness && cargo build --release --locked --offline)
build/reference/release/nfspulse --version
