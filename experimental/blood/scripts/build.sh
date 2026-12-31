#!/usr/bin/env bash
# Builds the Blood program to build/nfspulse.
#
# The output stays inside this directory: the Rust reference's `target` is never written to.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"

expected="blood 0.0.28 "
found="$(blood --version)"
if [[ "$found" != "$expected"* ]]; then
    echo "this directory is pinned to Blood 0.0.28, but \`blood --version\` says: $found" >&2
    exit 1
fi

mkdir -p build
blood check
blood build nfspulse.main -o build/nfspulse
build/nfspulse --version
