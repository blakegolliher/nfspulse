# nfspulse

A live NFS latency monitor for the terminal.

nfspulse probes NFS server endpoints with harmless requests and graphs the
latency of each one, second by second. It is made for comparing the many
virtual IP addresses of one NFS cluster, and it answers two questions:

- Which endpoint is slow?
- Is the time spent in the network, in the server's RPC layer, or in its
  metadata path?

nfspulse speaks the needed parts of ONC RPC and NFS version 3 itself, from
user space. It mounts nothing and writes nothing. It does not use the
kernel's NFS client, so it works on a machine that has no NFS mount at all,
and it measures the server and the network without the client's caches in
between.

```text
 nfspulse v3/tcp                                          3 endpoints, last 60s
 █ network  █ rpc  █ metadata  × no answer  █ unknown
┏ ▶ 10.0.0.1 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ p50 0.31  p99 0.31 ms ┓
┃  1.50 ┤                                                                      ┃
┃  1.00 ┤                                                                      ┃
┃  0.50 ┤                                                                      ┃
┃  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        ┃
┗ net 0.09  rpc 0.05  meta 0.17 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ loss 0.0% ┛
┌ 10.0.0.2 ───────────────────────────────────────────── p50 0.31  p99 0.31 ms ┐
│  1.50 ┤                                                                      │
│  1.00 ┤                                                                      │
│  0.50 ┤                                                                      │
│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        │
└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘
┌ 10.0.0.3 ▲ rpc slow ────────────────────────────────── p50 0.31  p99 1.10 ms ┐
│  1.50 ┤                                                                      │
│  1.00 ┤                    ▂▂▂▂▂▂▂▂▂▂                                        │
│  0.50 ┤                    ▇▇▇▇▇▇▇▇▇▇                                        │
│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▁▁▁▁▁▁▁▁▁▁                                        │
└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘
 ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit
```

On a terminal the three bands of each column have three colors. The third
endpoint's RPC layer turned slow ten seconds ago. The first endpoint is the
selected one, which the keys act on.

Version 1 covers NFSv3 over TCP, on IPv4 and IPv6, on Linux.

## Quick start

On any x86-64 Linux machine, these four lines download nfspulse and point
it at an NFS server. Put the name or an address of your server in place of
`nfs.example.com`:

```sh
curl -LO https://github.com/blakegolliher/nfspulse/releases/latest/download/nfspulse-x86_64-linux.tar.gz
tar xzf nfspulse-x86_64-linux.tar.gz
cd nfspulse-x86_64-linux
./nfspulse nfs.example.com
```

The live display comes up, with a graph for each address of the server.
`?` explains what is on it, and `q` quits and prints a summary of the run.
Nothing is installed and nothing is mounted. The download is one program
that needs no libraries and, for this, no root.

Three more things to try:

```sh
./nfspulse 10.0.0.{1..6}                   # six addresses side by side
./nfspulse --count 100 nfs.example.com     # no display: ten seconds, then a summary
sudo ./nfspulse --export /data --reserved-port nfs.example.com
```

The shell turns `10.0.0.{1..6}` into the six addresses from `10.0.0.1` to
`10.0.0.6`. The last line adds the metadata layer: nfspulse then also reads
the attributes of the root directory of the export `/data`. Most servers
allow that only from a reserved port, which is what `sudo` and
`--reserved-port` are for; see [Reserved ports](#reserved-ports).

## Installation

nfspulse is a single program without configuration files.

### A released build

The archive of the [quick start](#quick-start) holds a program for x86-64
Linux that is linked statically, so it does not depend on the libraries of
the system it runs on. It works from wherever it was unpacked. To put it on
the path of every user:

```sh
sudo install -m 755 nfspulse-x86_64-linux/nfspulse /usr/local/bin/
```

Every release has a checksum next to its archive. To compare the two:

```sh
curl -LO https://github.com/blakegolliher/nfspulse/releases/latest/download/nfspulse-x86_64-linux.tar.gz.sha256
sha256sum -c nfspulse-x86_64-linux.tar.gz.sha256
```

### From source

Building nfspulse needs Rust 1.88 or later.

```sh
cargo build --release
sudo install -m 755 target/release/nfspulse /usr/local/bin/
```

or, into `~/.cargo/bin`:

```sh
cargo install --path .
```

### Reserved ports

Many exports only talk to clients that connect from a source port below
1024. Against such an export, `--export` fails with advice to use
`--reserved-port`, and that option needs a privilege. Either run nfspulse
with `sudo`, or give the installed program the one capability it needs,
once:

```sh
sudo setcap cap_net_bind_service+ep /usr/local/bin/nfspulse
```

After that, `nfspulse --reserved-port ...` works for every user. This is
also the better choice if you set `NO_COLOR`, because `sudo` usually does
not pass that variable on.

Without `--export`, nfspulse sends only NULL calls and handshakes, which
servers answer from any port.

## Examples

```sh
nfspulse vip1 vip2 vip3                      # network and RPC only
nfspulse --export /data vip1 vip2 vip3       # adds the metadata layer
nfspulse --export /data --count 100 vip1     # no display, prints a summary
nfspulse --export /data --json vip1 vip2     # one JSON object per second
```

A target is a host name or an IP address. A name that resolves to several
addresses becomes one endpoint for each address, so the name of a cluster
is enough to watch all of its addresses:

```sh
sudo nfspulse --export /data --reserved-port cluster.example.com
```

| Option | Default | Meaning |
|---|---|---|
| `--export <PATH>` | none | Export whose root directory GETATTR reads |
| `--interval <MS>` | 100 | Time between probes of each RPC type, per endpoint (1 to 1000) |
| `--timeout <MS>` | 2000 | A probe with no reply by then counts as lost |
| `--count <N>` | none | Send N probes of each type, print a summary, exit |
| `--json` | off | Write JSON lines to standard output instead of the display |
| `--port <PORT>` | 2049 | NFS port |
| `--mount-port <PORT>` | ask the port mapper | MOUNT service port |
| `--reserved-port` | off | Use a source port below 1024 |

Without `--count` and `--json`, nfspulse shows the live display if standard
output is a terminal. If it is not, as in `nfspulse vip1 > file`, it probes
until it is interrupted and then prints the summary.

`--count` counts the NULL calls, and the GETATTR calls if there is an
export. Handshakes go out once a second for as long as those calls take:
`--count 100` at the default interval is a run of ten seconds, with ten
handshakes to each endpoint. With `--json` as well, the run writes its JSON
lines and no summary.

## What the layers mean

Each endpoint is probed in three ways, each of which reaches a little
further into the server:

| Probe | What it times | Rate |
|---|---|---|
| Handshake | A TCP connect to the NFS port, on a new connection each time | 1 per second |
| NULL | NFSv3 procedure 0, which the server answers without doing any work | every `--interval` |
| GETATTR | NFSv3 procedure 1 on the export's root directory | every `--interval` |

For every second, nfspulse takes the median of each probe and stacks the
differences:

| Layer | How it is computed | What it stands for |
|---|---|---|
| network | the handshake median | The way to the server and back, and the server's TCP stack |
| rpc | the NULL median minus the handshake median | What it costs to get a request through the server's RPC layer and a reply out |
| metadata | the GETATTR median minus the NULL median | What the server adds to look up the attributes of a directory |

The layers are estimates: differences between the medians of separate
probes, and not measurements of one request on its way through the server.
See [Limits](#limits) for what follows from that.

A column of the graph is therefore as high as the median GETATTR latency of
its second, or the median NULL latency without `--export`. A layer can never
be negative: if the NULL median is below the handshake median, the network
band ends at the NULL median and the RPC band is empty.

NULL and GETATTR share one long-lived connection, so both travel the same
path. GETATTR is sent half an interval after NULL, so the two do not wait
behind each other.

## Reading the display

**The panels.** One panel for each endpoint, one column for each second,
the newest at the right. All panels share one scale, so a slow endpoint
looks slow next to the others. The top of a frame carries the median and
the 99th percentile of the deepest probe over the seconds on screen, and
the bottom carries the three layers and the share of probes lost.

**The marks.**

| Mark | Meaning |
|---|---|
| `×` in red | A second in which the deepest probe got no answer |
| gray band, `?` without color | Latency that was measured but cannot be given to one layer, because a probe below it was not answered in that second |
| blank column | No data yet |
| `▶` | The selected endpoint, which `enter` and `h` act on. Its panel has a thick, bright frame, and its line in a list is shown in reverse video |
| `▼ down` | The connection failed; the bottom of the frame says why |
| `▲ rpc slow` | The layer stands out from the other endpoints |

A layer is called slow when it is more than 3 times the median of the same
layer of the other endpoints and at least 0.1 ms above it, for 5 seconds in
a row. This needs at least three endpoints.

**The keys.**

| Key | Action |
|---|---|
| `↑` `↓` or `k` `j` | Select the endpoint above or below |
| `page up` `page down` | Select the endpoint a page further up or down |
| `home` `end` | Select the first or the last endpoint |
| `enter` | Show the selected endpoint alone, and all again |
| `s` | Sort: worst first, or as given on the command line |
| `h` | Heatmap of the selected endpoint, and back |
| `l` | Linear or logarithmic scale |
| `?` | Help, and back |
| `esc` | Back: to all endpoints, out of the heatmap or the help |
| `q` or `Ctrl-C` | Quit and print the summary of the run |

A page is as many endpoints as the list has in sight. In the help, the
keys that select an endpoint scroll the text instead.

**Many endpoints.** When the terminal has no room for a panel of six rows
for each endpoint, the endpoints become a list with one line each, sorted
worst first, with the panel of the selected endpoint below it. Worst means
the largest share of probes lost, and then the highest median.

```text
  endpoints 1 to 30 of 100   last 17s             p50    p99    net    rpc   meta   loss
▶ 10.0.0.73 ▼ down           ×××××××××××××××××    n/a    n/a    n/a    n/a    n/a  95.2%
  10.0.0.37 ▲ rpc slow       ▂▂▂▂▂▂▂▅▅▅▅▅▅▅▅▅▅   2.39   7.03   0.08   2.10   0.22   0.0%
  10.0.0.42                  ▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁   0.62   6.51   0.06   0.25   0.31   0.0%
```

A line has the endpoint's figures for the time on screen and, where there
is room, a graph of its last seconds. One cell is one second. A block is as
high as the column that the second has in a panel, and has the color of the
layer that is most of its latency. The lines in sight share one scale, and
the heading says how many seconds the graphs show.

**The heatmap.** The layer graph draws one median for each second, and a
median hides the tail: nine fast probes and one that took a hundred times
longer have the same median as ten fast ones. The heatmap shows every
GETATTR probe of the selected endpoint (NULL without `--export`). One
column is one second, a row is a range of latency on a logarithmic scale,
and a cell is the denser, the more probes of its second fell into its
range. The row marked `×` counts the probes that got no answer.

```text
│     × ┤    ▒
│  31.6 ┤   ░
│  10.0 ┤
│  3.16 ┤
│  1.00 ┤
│ 0.316 ┤
│ 0.100 ┤████▒█
```

Here one probe of the fourth second took about 45 ms, and half the probes
of the fifth second were lost.

**Colors.** nfspulse uses 24-bit color if the terminal announces it with
`COLORTERM=truecolor`, and the 16 standard colors otherwise. With `NO_COLOR`
set it uses none, and tells the bands apart by their fill: `░` network, `▒`
rpc, `▓` metadata. Nothing on the display depends on color alone.

The display needs a terminal of at least 40 by 9 cells.

## The summary

With `--count`, and when the live display ends, nfspulse prints the figures
of the whole run for each endpoint:

```text
nfspulse summary: NFSv3 over TCP, interval 100 ms, timeout 2000 ms

10.0.0.1
  probe       probes    lost  errors    late       min       p50       p90       p99     p99.9       max
  handshake        1       0       0       0     0.479     0.479     0.479     0.479       n/a     0.479
  null             5       0       0       0     0.346     0.507     1.612     1.612       n/a     1.612
  getattr          5       0       0       0     0.625     0.744     0.896     0.896       n/a     0.896
  layers    network 0.479   rpc 0.028   metadata 0.237
```

Latencies are in milliseconds and cover answered probes only. `lost` counts
probes without an answer within the timeout, and `errors` counts probes the
server refused. `late` counts probes that were sent more than 1 ms behind
their schedule, which means the client itself was short of CPU. A probe
that is further behind than the timeout is not sent at all, and counts as
both lost and late. `p99.9` is printed only when a probe has at least
10,000 samples.

## JSON lines

With `--json`, nfspulse writes one JSON object to standard output for each
second of the run, and notes about endpoints to standard error. A line,
folded here:

```json
{"second":0,"timestamp_ms":1798545600370,"endpoints":[
  {"target":"vip1","address":"10.0.0.1",
   "handshake":{"answered":1,"lost":0,"error_replies":0,"late_sends":0,
                "min_ns":90000,"median_ns":90000,"max_ns":90000},
   "null":{"answered":10,"lost":0,"error_replies":0,"late_sends":0,
           "min_ns":130000,"median_ns":140000,"max_ns":170000},
   "getattr":{"answered":9,"lost":1,"error_replies":0,"late_sends":0,
              "min_ns":300000,"median_ns":310000,"max_ns":2000000},
   "layers":{"network_ns":90000,"rpc_ns":50000,"metadata_ns":170000}}]}
```

- `second` counts from zero at the start of the run. A probe belongs to the
  second in which it was scheduled, whenever its answer arrived.
- `timestamp_ms` is the wall-clock time at which the second began, in
  milliseconds since 1970 (UTC). It labels the line and is not used for any
  measurement.
- Latencies are whole nanoseconds. A value that was not measured is `null`,
  never zero.
- Without `--export`, the keys `getattr` and `metadata_ns` are left out.
- A line is written when every probe of its second has reached its outcome.
  On a healthy run that is as the second ends. A lost probe holds its line
  back until the timeout has passed, and later lines wait behind it, so
  lines are always complete and in order.
- A run that is interrupted ends with its last complete second.

For example, to follow the median GETATTR latency of every endpoint:

```sh
nfspulse --export /data --json vip1 vip2 |
  jq -c '[.second, (.endpoints[] | .getattr.median_ns)]'
```

## How latency is measured

- All times come from the monotonic clock.
- Probes are sent on a fixed timetable computed from the start of the run,
  not after the previous reply. A slow reply neither delays nor cancels
  later probes, so a server that stalls for a second shows up in every
  probe that falls into the stall, and several probes can be outstanding
  at once. Replies are matched to requests by transaction ID.
- A latency runs from just before the request is written to just after the
  last byte of its reply is read.
- A probe without a reply within `--timeout` is lost. It is counted as
  lost, never recorded as zero and never dropped. A reply that arrives
  later does not change that.
- nfspulse itself can fall behind its timetable: when it is short of CPU,
  when it is stopped and continued, or when its virtual machine is paused.
  A probe that is behind is sent at once and counted as a late send. A
  probe that is behind by more than `--timeout` is not sent any more: it is
  counted as lost and as a late send. Otherwise every probe of a pause
  would leave in one burst when nfspulse goes on, and its latency would be
  booked to a second in which nothing was measured.
- If the connection breaks, the probes that were outstanding are lost, the
  endpoint is shown as down, and nfspulse reconnects with a delay that
  doubles from 250 ms to 5 s.
- An endpoint that is out of reach when nfspulse starts is shown as down
  from the first second and tried again in the same way. That includes an
  endpoint whose NFS port answers while its MOUNT service or its port
  mapper gives no answer. nfspulse refuses to start in two cases only. One
  is a server that answers and says no, as for an export that it does not
  have. The other is a port given with `--mount-port` on which no endpoint
  hands out the export's file handle, although the NFS port of at least
  one of them answers: that port is most likely mistyped, and the run
  would lose every probe.
- The endpoints of a run are probed at different moments within the
  interval, so that the client does not have to send to all of them at
  once.
- The network layer comes from a TCP handshake and not from the kernel's
  round-trip estimate (`tcpi_rtt`). A server often delays its ACK and sends
  it with the RPC reply, so that estimate includes server time and would
  hide a slow RPC layer inside "network".
- On screen, p50 and p99 are exact: they come from the sorted samples of
  the seconds in view. The summary covers the whole run with a histogram
  that is accurate to three significant digits.

## Limits

Please read these before you draw conclusions from small differences.

- **The layers are estimates.** They are differences between the medians of
  separate probes, not measurements of one request passing through three
  stages. A difference of a few hundredths of a millisecond between two
  layers is within the noise. A layer that is three times that of its peers
  is not.
- **The handshake takes its own path.** Each handshake is a new connection
  from a new source port. Where the network balances connections over
  several links or paths, the handshake may travel a different one than the
  long-lived RPC connection, and the network layer then describes a path
  the NFS requests do not use.
- **A handshake is not a warmed-up request.** It is sent once a second on a
  cold connection, while NULL travels a connection that is always busy. The
  handshake can therefore take as long as a NULL call or longer, and the
  RPC layer shrinks towards zero. Measured against one server from a small
  virtual machine, the RPC layer read between 0.02 and 0.1 ms for that
  reason.
- **One handshake a second.** The network layer of a single second rests on
  one sample. It is steadier over the window, in the figures at the bottom
  of a panel, than in any single column.
- **Low probe rates.** With `--interval 1000` every second holds one sample
  of each probe, so each column is one measurement and not a median. A 99th
  percentile needs a hundred samples to mean anything: at one probe a
  second, the p99 over the last minute is simply the slowest probe of that
  minute. The heatmap, too, is only as dense as the probes.
- **High probe rates.** With a very short interval the client itself
  becomes part of the measurement. The `late` column of the summary and
  `late_sends` in the JSON output count the probes that left more than 1 ms
  behind schedule. If that number is more than a few percent of the probes,
  the latencies include the client's own delay.
- **The client's share.** Every latency includes the time the client needs
  to notice a reply: on the small virtual machine this was developed on,
  about 0.1 to 0.2 ms above what a packet capture showed. It is the same
  for every endpoint, so it does not disturb a comparison, but it is part
  of the network layer.
- **The slow label follows the graph.** It is worked out from seconds whose
  probes have all been answered or given up, so it appears and disappears
  about one timeout after the graph changes.
- **A down endpoint recovers at the pace of TCP.** A connection whose
  packets vanish is given up after `--timeout`. The new connection then
  waits for TCP's own retransmissions, so an endpoint can stay down for a
  second or so after its path is back.
- **IPv6** is implemented, and connecting over it is tested on the loopback
  address, but it has not been tried against a real NFS server.
- **Scope.** NFSv3 over TCP only. There is no NFSv4, UDP, RDMA or Kerberos,
  and no READ or WRITE probe.
- The summary table is 104 columns wide.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check
```

The protocol code is written from the RFCs: 5531 (ONC RPC), 4506 (XDR),
1813 (NFS version 3 and MOUNT version 3) and 1833 (the port mapper). The
tests include a small NFS server that runs on a loopback port, so they need
neither a real server nor root.

The source is meant to be read. `src/lib.rs` lists the modules from the
wire upwards, and every module begins with a description of what it is for.

`packaging/package.sh` builds the archive of a release into `target/dist`.

## License

nfspulse is released under the MIT license; see [LICENSE](LICENSE). The
licenses of the crates it is built from are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

A released build also contains the Rust standard library and the C library
musl, which it is linked against statically. Their notices are in the
`licenses` directory of the archive.
