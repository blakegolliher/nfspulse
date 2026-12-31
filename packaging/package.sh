#!/bin/bash
#
# Builds the archive that a release of nfspulse offers for download:
#
#   target/dist/nfspulse-x86_64-linux.tar.gz
#   target/dist/nfspulse-x86_64-linux.tar.gz.sha256
#
# The program in it is linked statically against the C library musl, so it
# runs on any x86-64 Linux, whatever C library that system has.
#
# Run it from anywhere:   packaging/package.sh
# It needs, once:         rustup target add x86_64-unknown-linux-musl

set -euo pipefail

target=x86_64-unknown-linux-musl
name=nfspulse-x86_64-linux

cd "$(dirname "$0")/.."
dist=target/dist
staging="$dist/$name"

# The notices of the Rust standard library come with the toolchain's
# documentation. Look for them before the build, which takes a minute.
std_notices="$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
if [[ ! -f "$std_notices" ]]; then
    echo "package.sh: $std_notices is missing; add it with" >&2
    echo "    rustup component add rust-docs" >&2
    exit 1
fi

# A program holds the paths of the source files that its panic messages
# name. Without these two options, those paths begin with the home
# directory of whoever built it.
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="--remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$PWD=nfspulse"

cargo build --release --locked --target "$target"

rm -rf "$staging"
mkdir -p "$staging/licenses"
cp "target/$target/release/nfspulse" "$staging/"
cp README.md LICENSE THIRD_PARTY_NOTICES.md "$staging/"

# THIRD_PARTY_NOTICES.md covers the crates. The program also contains the
# Rust standard library and, because it is linked statically, musl. The
# copy of musl's notice in this directory is that of musl 1.2.5, which Rust
# 1.95 links; compare it with the new release when Rust moves to another.
cp "$std_notices" "$staging/licenses/rust-standard-library.html"
cp packaging/musl-COPYRIGHT "$staging/licenses/musl.txt"

# The files are recorded as owned by root, and not by the account that built
# them, whose name is nobody's business.
tar -C "$dist" --owner=0 --group=0 --numeric-owner -czf "$dist/$name.tar.gz" "$name"
# The checksum file names the archive without a directory, so that
# `sha256sum -c` works wherever the two files are downloaded to.
(cd "$dist" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")

echo "package.sh: wrote $dist/$name.tar.gz and its .sha256"
