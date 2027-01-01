# 0009. `TCP_USER_TIMEOUT` through the foreign-call service

State: the approach is **approved by the project owner**
([0012](0012-owner-decisions-for-beta.md), decision 5): Blood's native interface to the
operating system where possible, and a narrowly scoped, documented foreign-call permission
where not. **Built in phase A2**, in `src/sockopt.blood`.

## Problem

When a server vanishes without closing its connection (power loss, a cut cable, a moved
address), the client's sends go unacknowledged and the kernel keeps retransmitting, by
default for many minutes. The reference sets `TCP_USER_TIMEOUT` to the probe timeout so that
the kernel gives the connection up, the prober notices, and reconnecting begins. Without it
the probes are still lost at their deadlines, one by one, but the connection is never
declared dead and no new one is opened.

The brief allows foreign code only narrowly: after showing that the native capability is
missing, weighing alternatives, writing the justification down, keeping it small and
isolated, and testing the boundary.

## Relevant Rust implementation

`src/connection.rs`: `socket.set_tcp_user_timeout(Some(self.timeout))` through the `socket2`
crate (which the reference added for this option), with a test that reads the option back.

## Blood-native alternatives

1. **Do without the option** and let the prober decide that a connection is dead: for
   instance, give it up after some number of consecutive losses. Pure Blood, but it changes
   when a reconnect happens, which a user can see, and it guesses at what the kernel knows.
2. **`std.sys.Net`**: it has calls for the options it uses itself (`set_nonblocking`,
   `set_v6_only`, `set_mark`, `set_broadcast`) and none for this one. *This is the missing
   native capability.*
3. **`std.os.set_option(fd, level, name, value)`**: a general `setsockopt` in the standard
   library. It needs the `std.os.Libc` service, and a package that uses that service must
   declare `ffi: Ffi {}` in its manifest. No C source, no foreign declaration and no unsafe
   block of our own.
4. Wait for a later Blood version to add the option to `std.sys.Net`.

## Selected approach

Alternative 3, isolated in one file, `src/sockopt.blood`, which is the only place that names
`std.os.Libc`:

```blood
/// Linux's TCP_USER_TIMEOUT (include/uapi/linux/tcp.h).
priv const TCP_USER_TIMEOUT: i32 = 18

std.os.set_option(fd, std.os.IPPROTO_TCP, TCP_USER_TIMEOUT, timeout_ms)
```

A failure to set the option is a failure to connect, as in the reference.

The endpoint does not call it directly. It asks for a service of one function,
`nfspulse.sockopt.UserTimeout`, which the program provides with the call above and the
simulated tests with a layer that records what was asked for. So the foreign-call service
reaches no signature but the one of that layer, and the tests of the reactor need no socket of
the kernel's.

The option is set on the RPC connection's socket as soon as there is one, which is before
the server has answered unless it answers at once, and on nothing else: a handshake socket
carries no data whose acknowledgement could be missing.

## Reasoning

The option is part of how the product behaves when a server dies, which is the moment a
monitoring tool exists for. Replacing it with a heuristic (alternative 1) would be a feature
change. Alternative 3 is the smallest thing that keeps the behaviour: one call that the
standard library already wraps, with one constant from the kernel's headers.

## Tradeoffs

The product's manifest gains `ffi: Ffi {}`, so it can no longer say "no foreign code" in one
line. The constant 18 is Linux's; the program is for Linux only, as the reference is.

## Evidence

Two things are to be shown, and each has its own test.

*The option is set.* `src/sockopt_tests.blood` opens real sockets, sets the option and reads it
back with `getsockopt`, for the shortest and the longest timeout, and checks that a socket
that is no TCP socket is a failure. `src/reactor_a2_tests.blood`: every RPC connection is told,
and no handshake socket is.

*The option does what it is for.* `scripts/user-timeout-behaviour.py` runs the program against
two servers on loopback and makes one vanish: a firewall rule drops what is sent to it, so its
client hears neither an acknowledgement nor a reset. It needs root and is not part of
`scripts/validate.sh`. On Linux 5.14, with a timeout of one second: a plain socket with the option is given up by
the kernel after 1.45 s, and one without it is still open when the script stops watching after
3 s. The program gave its connection up after 1.28 s, lost each of the 101 probes of the outage once, and was
connected again 2 s after the rule was gone. The other server's 191 probes were all answered.

## Known limitations

The kernel checks the limit when it retransmits, so a connection ends somewhat after the
timeout and not at it. The simulated network knows nothing of the option. The behaviour was
seen on one kernel, that of the development machine.

## Conditions to revisit

If a later Blood version gives `std.sys.Net` a call for the option (then the `ffi` block
goes away again); or if the project owner prefers alternative 1 as a deliberate change.
