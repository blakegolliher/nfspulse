#!/usr/bin/env bash
# Builds and tests the program on the systems that the beta is for, each in a container.
#
#     scripts/platform-check.sh                  # Rocky Linux 9, Ubuntu 22.04, Ubuntu 24.04
#     scripts/platform-check.sh ubuntu:22.04     # one of them, by the name of its image
#
# On each system: the versions of everything that matters, the build from source with the
# pinned compiler, the libraries that the built program needs, all the tests of the package
# in a debug and in an optimized build, and the checks of the running program's output and
# signals (scripts/output-and-signals.py) on two programs: the one just built there and the
# one built on this host (build/nfspulse), since a release is built once and run everywhere.
#
# WHAT THIS DOES NOT SHOW. A container has the system's C library, linker and tools, and the
# KERNEL OF THIS HOST. Nothing here says how the program does on the kernels of the other
# systems: on their epoll, their TCP, their signals. That needs a machine or a virtual
# machine with the system itself, and stays outstanding until it is done.
#
# It needs podman, the images, and a network for what each container installs for itself: a C
# linker, Python, and the Clang that Blood compiles its output with, which must be version 16
# or newer. Rocky Linux 9 and Ubuntu 24.04 have one among their own packages. Ubuntu 22.04
# ends at version 15, so there it comes from the LLVM project's packages (apt.llvm.org), as
# the compiler's own message advises. Nothing is installed on this host. The directory and
# the compiler are mounted read-only and the sources copied inside. The output of each system
# is kept in build/platforms/.
set -u
cd "$(dirname "$0")/.."
here="$PWD"
out=build/platforms
mkdir -p "$out"
for needed in build/nfspulse build/nfspulse-bench harness/target/release/fakefarm; do
    if [[ ! -x "$needed" ]]; then
        echo "$needed is missing: run scripts/build.sh and scripts/build-reference.sh first" >&2
        exit 2
    fi
done
images=("$@")
if [[ ${#images[@]} -eq 0 ]]; then images=(rockylinux:9 ubuntu:22.04 ubuntu:24.04); fi

inside='
set -u
failed=0
step() {
    local name="$1"; shift
    if "$@" > /tmp/step.log 2>&1; then
        echo "PASSED  $name"
    else
        echo "FAILED  $name (status $?)"; failed=1
        # Which tests, and where: the last lines say only how many.
        grep -B 1 -A 4 -E "^  (fail|timeout) " /tmp/step.log | head -n 80 | cut -c1-300 | sed "s/^/   ! /"
    fi
    tail -n "${KEEP:-3}" /tmp/step.log | cut -c1-300 | sed "s/^/   | /"
}
. /etc/os-release
echo "system: $PRETTY_NAME"
echo "kernel: $(uname -r) (the host'"'"'s)"
if command -v apt-get > /dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    step "the system packages: gcc, python3" bash -c "apt-get update -qq && apt-get install -y -qq gcc libc6-dev python3 binutils"
    if [ "$VERSION_ID" = 22.04 ]; then
        step "clang 18 from apt.llvm.org" bash -c "apt-get install -y -qq ca-certificates wget && wget -q -O /etc/apt/trusted.gpg.d/llvm.asc https://apt.llvm.org/llvm-snapshot.gpg.key && echo \"deb https://apt.llvm.org/jammy/ llvm-toolchain-jammy-18 main\" > /etc/apt/sources.list.d/llvm.list && apt-get update -qq && apt-get install -y -qq clang-18 lld-18 && ln -s /usr/bin/clang-18 /usr/local/bin/clang && ln -s /usr/bin/ld.lld-18 /usr/local/bin/ld.lld"
    else
        step "clang" apt-get install -y -qq clang lld
    fi
else
    step "the system packages: gcc, python3" dnf install -y -q gcc glibc-devel python3 binutils
    step "clang" dnf install -y -q clang lld
fi
echo "clang: $(clang --version 2>&1 | head -n 1)"
echo "C library: $(ldd --version 2>&1 | head -n 1)"
echo "linker: $(ld --version | head -n 1); $(gcc --version | head -n 1)"
mkdir /work && cp -r /source/src /source/package.blood /source/scripts /work/ && mkdir -p /work/harness/target/release /work/build
cp /source/harness/target/release/fakefarm /work/harness/target/release/
cd /work
export PATH=/toolchain/bin:$PATH BLOOD_HOME=/toolchain BLOOD_NO_VERDICT_CACHE=1
echo "compiler: $(blood --version)"
step "scripts/build.sh" scripts/build.sh
KEEP=8 step "what the program built here needs: ldd" ldd build/nfspulse
echo "newest C library version that the program built here asks for: $(objdump -T build/nfspulse | grep -o "GLIBC_[0-9.]*" | sort -Vu | tail -n 1)"
step "blood test" blood test
step "blood test --release" blood test --release
KEEP=20 step "output and signals, program built here" python3 -I scripts/output-and-signals.py
cp /source/build/nfspulse /source/build/nfspulse-bench build/
KEEP=20 step "output and signals, program built on the host" python3 -I scripts/output-and-signals.py
exit $failed
'
failed=0
for image in "${images[@]}"; do
    log="$out/${image//[:\/]/-}.log"
    echo "== $image"
    # The home directory of the compiler is a link farm of its own, so the whole of it is
    # mounted. The container may use the loopback interface it gets for itself and nothing of
    # this host.
    if podman run --rm --security-opt label=disable -v "$here:/source:ro" -v "$HOME/.blood:/toolchain:ro" -e HOME=/tmp \
        "docker.io/library/$image" bash -c "$inside" > "$log" 2>&1; then
        echo "   passed"
    else
        echo "   FAILED with status $?"
        failed=1
    fi
    sed 's/^/   /' "$log"
done
exit $failed
