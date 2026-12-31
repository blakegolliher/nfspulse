#!/usr/bin/env bash
# Fails if src/reference_vectors_tests.blood is not what the reference's RPC code writes today.
#
# The file is generated (harness/src/bin/refvectors.rs). It is kept in the repository so that
# the Blood tests run without a Rust toolchain; this script is what keeps it honest.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ ! -x harness/target/release/refvectors ]]; then
    echo "harness/target/release/refvectors is not there; run scripts/build-reference.sh first" >&2
    exit 1
fi
if harness/target/release/refvectors | cmp -s - src/reference_vectors_tests.blood; then
    echo "src/reference_vectors_tests.blood is current"
else
    echo "src/reference_vectors_tests.blood differs from what the reference writes; regenerate it:" >&2
    echo "  harness/target/release/refvectors > src/reference_vectors_tests.blood" >&2
    exit 1
fi
