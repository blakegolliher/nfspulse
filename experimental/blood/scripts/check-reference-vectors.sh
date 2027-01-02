#!/usr/bin/env bash
# Fails if a generated test file is not what the reference's code writes today:
#
#   src/reference_vectors_tests.blood    from the reference's RPC code   (harness/src/bin/refvectors.rs)
#   src/export_vectors_tests.blood       from its port mapper, MOUNT and NFS code (harness/src/bin/exportvectors.rs)
#   src/statistics_vectors_tests.blood   from its statistics and output  (harness/src/bin/statvectors.rs)
#
# The files are kept in the repository so that the Blood tests run without a Rust toolchain;
# this script is what keeps them honest.
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
check() {
    local program="$1" file="$2"
    if [[ ! -x "harness/target/release/$program" ]]; then
        echo "harness/target/release/$program is not there; run scripts/build-reference.sh first" >&2
        exit 1
    fi
    if "harness/target/release/$program" | cmp -s - "$file"; then
        echo "$file is current"
    else
        echo "$file differs from what the reference writes; regenerate it:" >&2
        echo "  harness/target/release/$program > $file" >&2
        status=1
    fi
}
check refvectors src/reference_vectors_tests.blood
check exportvectors src/export_vectors_tests.blood
check statvectors src/statistics_vectors_tests.blood
exit "$status"
