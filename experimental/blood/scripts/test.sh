#!/usr/bin/env bash
# Runs every test of the Blood package, then the property tests again on more seeds.
#
# `blood test` remembers results for unchanged code and says so (`cached=N`). This script is
# for the record of a milestone, so it runs every test afresh.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.blood/bin:$PATH"

export BLOOD_NO_VERDICT_CACHE=1

blood check
blood test
# The property tests take 8 seeds by default. 200 more, from a start that differs from the
# default's.
blood test --seeds 1000:200
# Once more as an optimized build, which is what build/nfspulse is.
blood test --release
