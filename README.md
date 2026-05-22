# Network Simulator

Our project for ITT351 (Computer Networks Lab) at NIT Srinagar: a simulator
that runs the whole TCP/IP stack, from bits on a cable up to a chat service
and a small FTP.

You describe a network in a text file: hosts, hubs, switches, routers, cables,
IP addresses and a timeline of things to do. The simulator then plays it out
and prints what every layer is doing as it happens. Nothing is faked between
devices. Every packet is built as real bytes, goes out as bits on a simulated
cable, and has to make it through hubs, switches and routers like it would on
a real network.

It is written in Rust with no external libraries.

![CSMA/CD on a hub](docs/images/hub_csma.png)

*Three PCs on a hub start talking at the same instant. The hub sees the
collision, everyone jams and backs off a random number of slots, and they get
through one after another.*

---

## Contents

- [Getting started](#getting-started)
- [What it can do](#what-it-can-do)
- [A look at the output](#a-look-at-the-output)
- [The test cases](#the-test-cases)
- [Writing your own scenario](#writing-your-own-scenario)
- [How it works inside](#how-it-works-inside)
- [Project layout](#project-layout)
- [Limitations](#limitations)
- [Team](#team)

---

## Getting started

You need Rust 1.88 or newer ([rustup.rs](https://rustup.rs)). Then:

```
git clone <this repo>
cd networkSimulator
cargo run --release
```

That builds the simulator and runs all nine test cases one after another. The
whole run takes well under a second; the logs are long, so you may want to run
one at a time:

```
cargo run --release -- scenarios/s1_tc2_hub_star.net
```

Logs get busy once all the layers are talking. `--layers` keeps only the ones
you care about:

```
cargo run --release -- --layers rip,icmp scenarios/s2_tc2_rip.net
cargo run --release -- --layers tcp,app  scenarios/s3_tc2_ftp_gbn.net
```

| option | what it does |
|---|---|
| `--layers LIST` | show only these layers: `phy`, `mac`, `arq`, `arp`, `ip`, `icmp`, `rip`, `udp`, `tcp`, `app` |
| `--seed N` | change the random seed (backoff slots, TCP sequence numbers, random noise). Same seed, same run |
| `--no-color` | plain text. Colour is turned off by itself when you pipe the output to a file |

Unit tests: `cargo test`.

---

## What it can do

**Physical layer**
- cables with a bit rate and a propagation delay, full or half duplex
- hubs that regenerate every signal out of every other port
- CSMA/CD: carrier sense, collision detection, jam signal, binary exponential backoff
- noise on a cable, either specific frames (`drop=3`) or a probability (`loss=0.03`)

**Data link layer**
- Ethernet II frames with a real CRC-32 checksum, so damaged frames get caught and dropped
- learning switches and bridges: learn, forward, filter, flood, with entry aging
- Stop-and-Wait, Go-Back-N and Selective Repeat flow control
- collision and broadcast domains worked out from the topology

**Network layer**
- routers with any number of interfaces, classless IPv4 addresses (validated)
- ARP with request/reply, a cache, retries, and packets held while waiting
- static routes and RIPv2, with longest prefix match
- TTL, ICMP echo (ping), time exceeded and unreachable messages

**Transport layer**
- well-known server ports and ephemeral client ports (49152 and up)
- TCP with a three-way handshake, a sliding window (GBN, SR or Stop-and-Wait), proper ACKs and FIN close
- UDP (RIP runs on top of it)

**Application layer**
- a chat service on port 194 that handles several clients at once
- a stripped-down FTP on port 21 with `GET` and `PUT`, with a CRC-32 printed on both ends so you can check the file arrived intact

---

## A look at the output

Every line is: time in seconds, the layer, the device, and what happened.

### Switch learning and domains

![switch learning](docs/images/switch_domains.png)

PC3 talks first, so the switch learns which side PC3 is on. When PC2 then
sends to PC3, both are on hub H1, so the switch hears the frame and drops it
instead of copying it over to the other hub. The domain count at the bottom is
calculated from the cabling, not typed in.

### Go-Back-N at the data link layer

![go back n](docs/images/arq_gbn.png)

Frame 3 is hit by noise and dropped by the CRC check. PC4 refuses everything
after it until frame 3 shows up again, and PC3 goes back and resends 3 to 6
when its timer runs out.

### ARP and longest prefix match

![routing](docs/images/routing_arp.png)

R1 has two routes that both cover 10.20.30.40: a `/8` towards R2 and a `/24`
towards R3. The `/24` wins. Each hop resolves the next one with ARP first,
holding the packet until the reply comes back, and the TTL goes down by one
at every router.

### RIP recovering from a cut cable

![rip](docs/images/rip_failover.png)

The routers learn every network from each other within a fraction of a
millisecond. When the R1-R3 cable is cut, R1 keeps believing in the old route
until it hasn't heard about it for 180 seconds, then picks up the longer way
round through R2 at the next update.

### Go-Back-N vs Selective Repeat, same loss

![gbn vs sr](docs/images/gbn_vs_sr.png)

The same file transfer runs twice and loses the same segment both times.
Go-Back-N throws away everything after the gap and resends 2 to 5.
Selective Repeat keeps 3, 4 and 5 buffered and resends only segment 2.

### Chat over the full stack

![chat](docs/images/chat.png)

Two chat windows on PC1, each with its own ephemeral port (49152 and 49153),
talking to the same server port on PC2. The server keeps the two
conversations apart by port number.

### Domains in a bigger network

![domains](docs/images/full_stack_domains.png)

The last test case puts everything together: two hubs joined by a bridge,
three routers running RIP, two switched LANs, and a noisy link in the middle.

---

## The test cases

All of them live in [`scenarios/`](scenarios) and map to the assignment's
test cases, one file each.

| file | what to look for |
|---|---|
| `s1_tc1_point_to_point.net` | two PCs on one cable; the third frame is corrupted and rejected by the CRC; both ends send at once without colliding (full duplex) |
| `s1_tc2_hub_star.net` | five PCs on a hub; every PC hears every frame but only the addressee keeps it; collisions and backoff |
| `s1_tc3_switch.net` | switch learning, a collision on a half-duplex cable, and all three flow control protocols recovering a lost frame |
| `s1_tc4_two_hubs_switch.net` | two hub stars joined by a switch; flooding, filtering, broadcast; 2 collision domains and 1 broadcast domain |
| `s2_tc1_arp_static_routing.net` | ARP, static routes, longest prefix match, TTL running out, unreachable network |
| `s2_tc2_rip.net` | RIPv2 converging, a cable being cut, and the network finding another path |
| `s3_tc1_chat.net` | chat across a router, two processes on one host with different ephemeral ports |
| `s3_tc2_ftp_gbn.net` | a file transfer with a lost segment, Go-Back-N and Selective Repeat side by side |
| `s3_tc3_full_stack.net` | everything together, with chat, a download and an upload over a link that corrupts 3% of frames |

---

## Writing your own scenario

A scenario is a plain text file. This one builds a two-PC LAN, pings across
it, and opens a chat:

```
title tiny LAN

host PC1 PC2
switch S1 ports=2
link PC1 S1 bw=100M
link PC2 S1 bw=100M

ip PC1 10.0.0.1/24
ip PC2 10.0.0.2/24
serve PC2 chat replies="hi there!"

at 0     ping PC1 10.0.0.2 count=1
at 10ms  chat PC1 10.0.0.2 "hello" mode=sr window=2
at 50ms  show arp PC1
```

The main pieces:

- **devices**: `host`, `router`, `switch`, `bridge`, `hub` (ranges like `PC1..PC5` work)
- **cables**: `link A B` with `bw=`, `delay=`, `duplex=half`, `drop=`, `loss=`
- **config**: `ip`, `route ... via ...`, `rip`, `file`, `serve chat|ftp`
- **actions**: `send`, `broadcast`, `arq`, `ping`, `chat`, `ftp get|put`, `linkdown`, `note`
- **tables**: `show topology|domains|routes|arp|mac|stats`

Everything is explained, with all the options, in
[docs/SPEC.md](docs/SPEC.md). If you make a mistake the simulator tells you
which line, e.g. `line 5: H1 has no free port left`.

---

## How it works inside

It is a discrete-event simulator. There is a clock (in nanoseconds) and a
queue of things that are about to happen: a frame finishing on a cable, a
signal reaching a hub, a retransmission timer going off, a command from the
scenario. The main loop takes the earliest one, lets the right device handle
it, and that usually puts more events in the queue.

Because of that, all layers on all devices really do run side by side. RIP
keeps sending updates in the middle of a file transfer, and two PCs can start
transmitting in the same nanosecond and collide.

A few design choices worth knowing:

- Hosts and routers are the same code. A router is just a node that forwards
  packets that aren't for it.
- A hub has no logic of its own. All connected hubs and their cables become one
  shared segment, and the physical layer handles collisions on it.
- Go-Back-N, Selective Repeat and Stop-and-Wait live in one engine
  (`src/arq.rs`) that both the data link layer and TCP use.
- A lost frame is never just deleted. A bit gets flipped, and it's the CRC at
  the next hop that catches it and throws it away.

---

## Project layout

```
src/
  main.rs        command line
  log.rs         the per-layer log output
  sim/           clock, event queue, main loop
  phy/           cables, shared segments, CSMA/CD
  datalink/      MAC addresses, Ethernet frames, CRC-32, switch/bridge, link-layer ARQ
  arq.rs         sliding window engine
  net/           IPv4, ARP, ICMP, routing table, RIP messages
  transport/     ports, UDP, TCP
  app/           chat and file transfer
  node/          hosts and routers, split by layer
  devices.rs     the kinds of device
  topology.rs    collision and broadcast domains
  scenario/      the scenario file parser
scenarios/       the nine test cases
docs/
  SPEC.md        full specification: file format, packet formats, protocol details
  images/        the screenshots in this README
cn_project_report.pdf
```

---

## Limitations

We kept a few things simpler than the real protocols:

- TCP numbers segments instead of bytes, uses a fixed timeout, and has no
  congestion control.
- No IP fragmentation; every packet in the test cases fits in one frame.
- An interface doesn't notice when its cable is unplugged. Routes over it only
  disappear when RIP times them out.
- There's no graphical interface; everything comes out as logs and tables.

---

## Team

| roll no. | name |
|---|---|
| 2023BITE016 | Mohammad Adab |
| 2023BITE048 | Hamza Mehmood |
| 2023BITE068 | Shoaib Altaf |
| 2023BITE058 | Sheikh Samee ul Haq |

The project report is in [cn_project_report.pdf](cn_project_report.pdf).
