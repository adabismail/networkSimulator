# netsim specification

ITT351 Computer Networks Lab, NIT Srinagar. Network simulator implementing the
full protocol stack.

| revision | covers | notes |
|---|---|---|
| 0.1 | Submission 1 | physical layer, hubs, switches, bridges, CSMA/CD, CRC-32, ARQ |
| 0.2 | Submission 2 | routers, IPv4, ARP, static routing, RIPv2, ICMP |
| 0.3 | Submission 3 | ports, UDP, TCP with sliding windows, chat and file transfer |

This document describes what the simulator accepts as input, what it prints,
and how each protocol behaves. It is updated with every submission.

---

## 1. Overview

netsim is a discrete-event simulator written in Rust (2021 edition, no external
crates). A scenario file describes a topology, its configuration and a
timeline of actions. The simulator builds the network and then processes
events in time order until the timeline is finished.

There is no "pick a layer" menu. Every device runs its whole stack the whole
time: while a file transfer is going on, RIP keeps sending updates, ARP entries
get resolved, and hubs keep detecting collisions. What each layer did is shown
by printing one log line per action, tagged with the layer.

### 1.1 Time

Simulated time is an unsigned 64-bit count of nanoseconds. Events at the same
instant are handled in the order they were scheduled. Logs print time in
seconds with microsecond resolution, e.g. `   7.000527`.

### 1.2 Devices

| kind | layers | notes |
|---|---|---|
| host | 1 to 7 | one interface `eth0` |
| router | 1 to 3 (+ a TCP stack it does not use) | interfaces `eth0`, `eth1`, ... forwards IPv4 |
| switch | 1 to 2 | learning switch, default 8 ports |
| bridge | 1 to 2 | same logic as a switch, default 2 ports |
| hub | 1 | repeats bits, default 8 ports |

Hosts and routers are built from the same code (`src/node`): a router is a
node that forwards datagrams not addressed to it.

### 1.3 Source layout

```
src/sim        event queue, clock, main loop, scenario execution
src/phy        cables, shared segments, CSMA/CD, noise
src/datalink   MAC addresses, Ethernet frames, CRC-32, switch/bridge, link ARQ
src/arq.rs     sliding window engine (Stop-and-Wait, Go-Back-N, Selective Repeat)
src/net        IPv4 packets and addresses, ARP, ICMP, routing table, RIP messages
src/transport  port table, UDP, TCP
src/app        chat and file transfer
src/node       host/router behaviour, split by layer (l2, ip, rip, sockets)
src/topology.rs  collision and broadcast domain counting
src/scenario   scenario parser
```

---

## 2. Running

```
netsim [--layers LIST] [--seed N] [--no-color] [scenario.net ...]
```

* With no file arguments every `*.net` file in `./scenarios` runs in name order.
* `--layers phy,mac,arq,arp,ip,icmp,rip,udp,tcp,app` limits the output to
  those layers. `dl` is accepted for `mac`, `net` for `ip`. `SIM` lines
  (tables, notes, summaries) are always printed.
* `--seed N` (default 7) seeds the generator used for backoff slots, TCP
  initial sequence numbers and random noise. The same seed always gives the
  same run.
* Colour is used only when standard output is a terminal.

Exit status is 0 when all scenarios ran, 1 if any failed to parse or build,
2 for bad command line options.

---

## 3. Scenario files

Plain text, one statement per line. `#` starts a comment. Words are separated
by spaces; text with spaces goes in double quotes (`\"` and `\n` work inside).
Options are written `key=value` and may come in any order after the
positional arguments. `key="value with spaces"` is allowed.

Errors are reported with the line number, for example
`line 5: H has no free port left`.

### 3.1 Units

| quantity | syntax | examples |
|---|---|---|
| time | number + `ns`, `us`, `ms`, `s`, `min` (plain `0` is allowed) | `250us`, `1.5ms`, `40s` |
| bit rate | number, optionally `k`, `M`, `G` | `10M`, `100M`, `1G` |
| lists | comma separated, no spaces | `drop=3,7` |

### 3.2 Topology and configuration statements

These are applied before the clock starts, in file order.

| statement | meaning |
|---|---|
| `title TEXT` | heading printed above the run |
| `end TIME` | stop the clock at TIME (default: 60 s after the last timed command) |
| `host NAME...` | end devices. `PC1..PC5` expands to PC1, PC2, ... PC5 |
| `router NAME... [ports=N]` | routers, default 2 interfaces |
| `switch NAME... [ports=N]` | switches, default 8 ports |
| `bridge NAME... [ports=N]` | bridges, default 2 ports |
| `hub NAME... [ports=N]` | hubs, default 8 ports |
| `link A[:PORT] B[:PORT] [options]` | a cable. Without a port the first free one is used. Ports are named `eth0`, `eth1`... on hosts and routers and `port0`, `port1`... (or just `0`, `1`) on the others |
| `ip DEV[:IFACE] A.B.C.D/LEN [gw GATEWAY]` | address an interface; `gw` adds a default route |
| `route DEV NETWORK/LEN via NEXTHOP` | static route; `default` means `0.0.0.0/0` |
| `rip ROUTER...` | run RIPv2 on all addressed, cabled interfaces of these routers |
| `file DEV NAME "contents"` or `file DEV NAME size=N` | put a file on a host (generated text when `size` is given) |
| `serve DEV chat [replies="a\|b\|c"]` | start the chat server on tcp/194, optionally with scripted replies |
| `serve DEV ftp` | start the file server on tcp/21 |

Link options:

| option | default | meaning |
|---|---|---|
| `bw=RATE` | `10M` | bit rate, sets serialization time |
| `delay=TIME` | `2us` | propagation delay end to end |
| `duplex=half\|full` | `full` | half duplex makes the two ends share the wire with CSMA/CD. Cables to a hub are always half duplex |
| `drop=N,M` | none | corrupt the Nth, Mth frame that crosses this cable (counted over both directions) |
| `loss=P` | `0` | corrupt each frame with probability P |

"Corrupt" means one random bit is flipped. Frames are never silently
deleted: the receiver's CRC check finds the damage and drops the frame,
exactly as it would on a real cable.

### 3.3 Timed commands

`at TIME COMMAND ...` schedules a command. A command written without `at`
runs at time 0.

| command | meaning |
|---|---|
| `note TEXT` | print a marker line, handy for explaining a test |
| `send FROM TO "text"` | raw Ethernet frame (type 0x88b5) from host FROM to host TO's MAC address |
| `broadcast FROM "text"` | raw frame to ff:ff:ff:ff:ff:ff |
| `arq FROM TO [mode=sw\|gbn\|sr] [window=N] [frames=N] [size=N] [lose=N,M]` | reliable link-layer transfer of N frames (type 0x88b6). `lose` corrupts the first transmission of those frame numbers |
| `ping FROM ADDRESS [count=N] [ttl=N]` | ICMP echo, one per second |
| `chat FROM ADDRESS "line" "line"... [tcp options]` | open a chat session to ADDRESS:194 and say each line in turn, waiting for a reply each time |
| `ftp FROM ADDRESS get\|put FILE [tcp options]` | download or upload FILE over tcp/21 |
| `show topology` | devices, interfaces, addresses, cables |
| `show domains` | collision and broadcast domains with their members |
| `show routes DEV` | routing table |
| `show arp DEV` | ARP cache |
| `show mac DEV` | MAC table of a switch or bridge |
| `show stats` | physical layer counters |
| `linkdown A B` / `linkup A B` | cut or restore the cable between two devices (point-to-point cables) |

TCP options for `chat` and `ftp`:

| option | default | meaning |
|---|---|---|
| `mode=sw\|gbn\|sr` | `gbn` | sliding window scheme for both directions |
| `window=N` | 4 | window size in segments |
| `mss=N` | 64 | largest payload per segment, bytes |
| `rto=TIME` | 40ms | retransmission timeout |
| `lose=N,M` | none | segments with these relative sequence numbers are lost the first time. For `chat` and `ftp put` this hits the client's outgoing data (the frame is corrupted on the first cable); for `ftp get` it hits the incoming file data |

### 3.4 Example

```
title tiny LAN
host PC1 PC2
switch S1 ports=2
link PC1 S1 bw=100M
link PC2 S1 bw=100M
ip PC1 10.0.0.1/24
ip PC2 10.0.0.2/24
serve PC2 chat replies="hi!"
at 0     ping PC1 10.0.0.2 count=1
at 10ms  chat PC1 10.0.0.2 "hello" mode=sr window=2
at 50ms  show arp PC1
```

---

## 4. Output

Every log line has the same shape:

```
<time s> <layer> <device> <message>
   0.002056 MAC  PC2     eth0: FCS check failed (frame says 9ebd87d0, computed 730504f0), frame discarded
```

| tag | layer | what is logged |
|---|---|---|
| `PHY` | physical | bits put on a cable, bits received, hub repeating, carrier sense, collisions, jam, backoff, noise |
| `MAC` | data link | frames built (type, destination, size, FCS), accepted or discarded, switch learning / forwarding / flooding / filtering |
| `ARQ` | data link | link-layer sliding window: frames sent, ACKs, timeouts, retransmissions |
| `ARP` | network | requests, replies, cache updates, held datagrams |
| `IP` | network | datagrams sent, delivered and forwarded (with the matching route), TTL expiry |
| `ICMP` | network | echo request/reply with round trip time, error reports |
| `RIP` | network | updates sent, routes learned, changed, timed out |
| `UDP` | transport | datagrams with no listener |
| `TCP` | transport | port binding, handshake, data segments, ACKs, window position, timeouts, teardown |
| `APP` | application | what the services say and receive |
| `SIM` | - | `show` tables, `note` markers (`>>>`), end-of-run summary |

`show` commands print an indented block under a `SIM -- title --` line.

---

## 5. Physical layer

### 5.1 Cables

A cable joins two ports. Sending a frame of B bytes takes `8B / bw` seconds
to serialize, and the last bit arrives `delay` later. A port sends one frame at
a time and keeps a queue; frames leave back to back with a 96-bit-time gap.

* **Full duplex** cables (the default between two non-hub devices) carry both
  directions at once; there are no collisions.
* **Half duplex** cables, and every cable plugged into a hub, become part of a
  **shared segment**. All hubs connected to each other plus their cables form
  one segment. A half-duplex cable between two devices is a segment of two.

### 5.2 Hubs

A hub does not look at frames. When a signal arrives on one port the hub
regenerates it out of every other port (`bits on port2, regenerated out of
ports 0,1,3,4`). Every station on the segment receives every frame and the
MAC layer of each decides whether to keep it.

### 5.3 CSMA/CD

Stations on a shared segment follow 1-persistent CSMA/CD as in IEEE 802.3:

1. **Carrier sense.** If a signal (or jam) is currently arriving, wait until
   it ends plus the 96-bit inter-frame gap, then try again.
2. **Transmit.** The signal reaches the hub after the cable delay and is
   repeated to the other stations.
3. **Collision detect.** If two signals overlap at the hub, the hub reports a
   collision and the segment is jammed. Each sender notices when the other
   signal reaches it, stops and sends a 32-bit jam.
4. **Backoff.** After the k-th collision of a frame the station waits a
   random number of slots from 0 to 2^min(k,10) - 1, one slot being 512 bit
   times (51.2 us at 10 Mb/s). After 16 failed attempts the frame is dropped.

Collided frames are never delivered.

### 5.4 Noise

`drop=` and `loss=` on a cable flip one random bit of an arriving frame. The
physical layer logs it; the receiver's FCS check then rejects the frame.

---

## 6. Data link layer

### 6.1 Addresses

Each interface gets `00:1a:2b:DD:DD:PP`, where DDDD is the device number in
declaration order and PP the port number. `ff:ff:ff:ff:ff:ff` is broadcast.
IPv4 multicast groups map to `01:00:5e:...` as usual (RIP uses
`01:00:5e:00:00:09`).

### 6.2 Frame format

```
+----------+----------+------+----------------------+--------+
| dst (6)  | src (6)  | type | payload (46..n)      | FCS(4) |
+----------+----------+------+----------------------+--------+
```

* type: `0x0800` IPv4, `0x0806` ARP, `0x88b5` raw text (S1 tests), `0x88b6` link ARQ.
* Payloads shorter than 46 bytes are padded with zeros, so the smallest frame is 64 bytes.
* FCS is CRC-32 (IEEE 802.3, polynomial 0x04C11DB7, reflected, init and final XOR
  0xFFFFFFFF) over header and payload, stored little-endian.
* Raw text payloads start with a 2-byte length so padding can be removed.

### 6.3 Receiving

A NIC checks the FCS first (bad frames are logged and dropped), then the
destination: its own address and broadcast are accepted, multicast only for
joined groups (silently), anything else is logged as "not mine, discarded".

### 6.4 Switches and bridges

Store and forward. For every good frame:

1. **Learn**: remember source address -> arrival port (entries age out after 300 s).
2. **Forward**: if the destination is known on another port, send it only there.
3. **Filter**: if the destination is known on the arrival port, drop it.
4. **Flood**: unknown, broadcast and multicast destinations go out of every
   other cabled port.

A bridge is the same algorithm with two ports by default; it exists as its own
device so topologies can use one where the theory calls for it.

### 6.5 Link-layer flow control (ARQ)

The `arq` command runs a reliable transfer directly over Ethernet. PDU
(inside a type 0x88b6 frame):

```
+------+------+--------+-----+----------+--------+---------+
| kind | mode | window | sid | seq (4)  | len(2) | data    |
+------+------+--------+-----+----------+--------+---------+
kind 0 = data, 1 = ack; mode 0 = Stop-and-Wait, 1 = Go-Back-N, 2 = Selective Repeat
```

`sid` keeps separate transfers between the same pair apart. The sliding
window engine (`src/arq.rs`) is shared with TCP:

| | sender window | receiver window | ACK means | on timeout |
|---|---|---|---|---|
| Stop-and-Wait | 1 | 1 | next frame expected | resend the outstanding frame |
| Go-Back-N | N | 1 | next frame expected (cumulative) | resend every unacknowledged frame |
| Selective Repeat | N | N | that one frame | resend only the frame whose timer ran out |

Go-Back-N keeps one timer for the oldest frame; Selective Repeat keeps one per
frame. The link-layer timeout is 5 ms. Sequence numbers start at 0 and are not
wrapped (32 bits is more than any test needs).

### 6.6 Collision and broadcast domains

`show domains` works them out from the cabling: every cable is a collision
domain on its own, and cables meeting at a hub merge into one. Broadcast
domains merge cables at hubs, switches and bridges; only routers separate
them. Members are listed per domain (switch ports appear in the collision
list so it is clear which side of the switch a domain is on).

---

## 7. Network layer

### 7.1 Addressing

Addresses are classless (`a.b.c.d/len`). An interface address is rejected
if it is the network or broadcast address of its subnet, unspecified,
loopback, multicast, or the prefix leaves no host space (/31 is allowed for
point-to-point links). The gateway given with `gw` must be inside the subnet.
`show topology` also prints the dotted mask and the classful class of each
address for reference.

### 7.2 IPv4 datagrams

Real 20-byte headers (version 4, IHL 5, total length, identification, DF set,
TTL, protocol, header checksum per RFC 1071, source, destination). Hosts send
with TTL 64; RIP uses TTL 1. A datagram with a bad checksum is dropped.

### 7.3 Routing table and forwarding

Each entry has destination network, next hop (or "directly"), interface,
origin (`C` connected, `S` static, `R` RIP), metric and age. Lookup picks
the **longest matching prefix**; on equal prefixes connected beats static
beats RIP, then the lower metric wins. Routes with metric 16 are ignored.

A router receiving a datagram not addressed to it:

1. drops it if TTL <= 1 and sends ICMP time exceeded to the source,
2. drops it if no route matches and sends ICMP network unreachable,
3. otherwise decrements TTL, recomputes the checksum and sends it to the
   route's next hop (or the destination itself for connected networks).

Hosts drop datagrams that are not for them.

### 7.4 ARP

RFC 826 packets (28 bytes, Ethernet/IPv4). When the next hop is not in the
cache, the datagram is held and a broadcast request goes out; it is repeated
every second, and after 3 unanswered requests the held datagrams are dropped.
The target answers with a unicast reply. A node caches the sender of any
request aimed at it, and refreshes entries it already has. Entries live 300 s.

### 7.5 ICMP

Echo request/reply (ping, with round trip time), time exceeded (code 0),
destination unreachable (network 0, port 3). Error messages quote the
original IP header plus 8 bytes and are never sent about other ICMP errors.

### 7.6 RIP version 2

Distance-vector routing following RFC 2453, implemented directly (no
external code). Messages go in UDP from port 520 to 520, addressed to
224.0.0.9.

| parameter | value |
|---|---|
| metric | hop count, connected networks 1, infinity 16 |
| periodic update | every 30 s (first one 1-300 ms after start) |
| route timeout | 180 s without an update -> metric 16 |
| garbage collection | removed 120 s after reaching 16 |
| triggered update | 1 s after any change |
| loop prevention | split horizon with poisoned reverse |

On start a router sends a request on every interface and neighbours answer
with their tables, so the first routes appear within microseconds. For each
received entry the router adds 1 and installs it if the network is new, if
the advertiser is the current next hop (refresh or change), or if the new
metric is lower than the current one (Bellman-Ford relaxation). Connected and
static routes are never replaced. Static routes are not advertised.

---

## 8. Transport layer

### 8.1 Ports

| range | use |
|---|---|
| 0-1023 | well-known: 21 file transfer, 194 chat, 520 RIP |
| 1024-49151 | registered (unused) |
| 49152-65535 | ephemeral, handed out in order per host |

Every client connection binds a new ephemeral port, which is released when
the connection closes. Servers listen on their well-known port and tell
connections apart by the remote address and port.

### 8.2 UDP

8-byte header (ports, length, checksum over the pseudo-header). Used by RIP.
A datagram to a port nobody listens on gets ICMP port unreachable.

### 8.3 TCP

Segment format is the real TCP header: ports, sequence number, ACK number,
data offset, flags (FIN, SYN, RST, PSH, ACK), window, checksum over the
pseudo-header, urgent pointer (unused). SYN segments carry two options:

* MSS (kind 2, length 4)
* the sliding window scheme (kind 253, length 3, one byte: 0 SW, 1 GBN, 2 SR).
  Kind 253 is reserved for experiments by RFC 4727.

Behaviour:

* **Handshake**: SYN -> SYN+ACK -> ACK. The server adopts the client's scheme,
  window and MSS. SYN, SYN+ACK and FIN are resent every RTO, up to 6 attempts in all.
* **Data**: application data is cut into MSS-sized segments and sent through
  the sliding window engine (section 6.5). **Sequence numbers count segments,
  not bytes.** On the wire they are offset by a random ISN; logs show them
  relative to the ISN (starting at 0) the way Wireshark does.
* **ACKs** are separate segments with only the ACK flag. Go-Back-N and
  Stop-and-Wait ACKs are cumulative; Selective Repeat ACKs name one segment.
* **Flow control**: the sender's window is the smaller of its own setting and
  the window the receiver advertised in the handshake.
* **Close**: when the application closes and every byte is acknowledged, a
  FIN goes out. The peer answers FIN+ACK once it has received all data in
  order, and the closer replies with a final ACK.
* A segment for a port with no listener is answered with RST.

---

## 9. Application layer

Both services are part of the simulator (no external programs) and run over
the TCP above. Messages are newline-terminated text.

### 9.1 Chat (tcp/194)

* On connect the server sends `welcome to the chat on <host>`.
* The client waits for each server line and answers with its next message;
  when it has nothing left it closes the connection.
* The server answers every line with the next of its scripted `replies`, or
  `noted: <line>` when they run out. Several clients can be connected at once.

### 9.2 File transfer (tcp/21)

A cut-down FTP over a single connection:

```
client: GET <name>\n
server: 150 <name> <size>\n<size bytes>      or   550 no such file\n

client: PUT <name> <size>\n<size bytes>
server: 226 stored <name>\n
```

Both sides print the CRC-32 of the file so the copy can be checked against
the original. A downloaded file is stored on the client host.

---

## 10. Test cases

| id | assignment requirement | file | expected result |
|---|---|---|---|
| S1-TC1 | two end devices with a dedicated connection | `s1_tc1_point_to_point.net` | frames delivered; frame 3 fails the CRC; simultaneous sends both arrive; 1 collision / 1 broadcast domain |
| S1-TC2 | star of five devices on a hub, real hub behaviour | `s1_tc2_hub_star.net` | every station receives every frame, only the addressee keeps it; three simultaneous senders collide and back off until all three get through; 1 / 1 domains |
| S1-TC3 | switch with five devices, access control and each flow control protocol, domain count | `s1_tc3_switch.net` | MAC table fills as hosts speak; a timed collision on a half-duplex cable is resolved by backoff; SW resends one frame, GBN resends 3..6, SR resends only 3; 5 collision / 1 broadcast domain |
| S1-TC4 | two hub stars joined by a switch, all 10 talk, domain count | `s1_tc4_two_hubs_switch.net` | switch floods unknown destinations, filters PC2 -> PC3, broadcast reaches all ten; 2 collision / 1 broadcast domain |
| S2-TC1 | router configuration, classless addresses, ARP, static routing, longest mask match | `s2_tc1_arp_static_routing.net` | ARP request/reply on each hop; 10.20.30.40 goes via the /24 (R3), 10.5.0.10 via the /8 (R2); TTL 2 expires at R3; 8.8.8.8 gives network unreachable |
| S2-TC2 | dynamic routing (RIP) | `s2_tc2_rip.net` | all routers learn all six networks within milliseconds; after the R1-R3 cable is cut the route times out at about 215 s and R1 switches to the 3-hop path via R2 |
| S3-TC1 | well-known and ephemeral ports, process-to-process, application service | `s3_tc1_chat.net` | two chat processes on PC1 use ports 49152 and 49153 to the same server port 194 and hold separate conversations |
| S3-TC2 | sliding window at the transport layer, second application service | `s3_tc2_ftp_gbn.net` | 7 segments, window 4, segment 2 lost: GBN resends 2..5, SR resends only 2; both copies have CRC-32 d5247af5 |
| S3-TC3 | whole stack working together | `s3_tc3_full_stack.net` | RIP converges, ping, chat, download and upload all complete across a link that corrupts 3% of frames |

---

## 11. Simplifications

* TCP counts segments rather than bytes, has a fixed RTO, and no congestion
  control or TIME-WAIT.
* Sequence numbers in the ARQ engine do not wrap.
* Hubs connected to each other are modelled as one segment with the
  propagation delay of the station cables only.
* An interface does not notice that its cable is down; routes over it age out
  through RIP instead.
* No IP fragmentation; every datagram fits in one frame in the scenarios.


## 12. References

* IEEE 802.3, Ethernet: frame format, CRC-32, CSMA/CD and backoff parameters.
* RFC 791, Internet Protocol.
* RFC 792, Internet Control Message Protocol.
* RFC 826, An Ethernet Address Resolution Protocol.
* RFC 768, User Datagram Protocol.
* RFC 793 / RFC 9293, Transmission Control Protocol.
* RFC 1071, Computing the Internet Checksum.
* RFC 2453, RIP Version 2.
* RFC 4727, experimental values for TCP options (kind 253).
* RFC 959, File Transfer Protocol (the reply codes 150/226/550 are borrowed from it).
* B. A. Forouzan, *Data Communications and Networking*, for the sliding
  window protocols and domain counting rules.

No third-party source code is used. Shortest paths are computed by RIP's own
distance-vector updates.
