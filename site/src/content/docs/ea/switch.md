---
title: Ethernet and the BCM53125 switch
description: The PHY-less e1000, the managed switch behind it, and a port map settled by a controlled traffic test.
sidebar:
  order: 7
---

The EA3's networking is the one genuinely new subsystem versus the EA1, and it
is not shaped the way it looks.

```
stock:
eth0        e1000 (PCI 01:0c.0), MAC 00:0F:FF:94:EE:02
            dmesg: "GBE working in Internal Fake Phy Mode"
                   "e1000_copper_link_preconfig: Phy ID = 0x3625f20"
switch      spi-bcm53125 on spi0.1
            resets: gb_sw_reset (gpio8), gb_eth_reset (gpio5)
```

**The e1000 MAC doesn't talk to a PHY at all.** It runs a fixed RGMII link
into switch port 5 (stock calls this "internal fake phy" mode), and the
**BCM53125 managed switch sits behind it on SPI, not MDIO**. The two external
RJ45s are switch ports; the CPU is another switch port.

This is why openHC's e1000 patches give the GbE a phylink fixed link from its
`fixed-link` node ([device tree](/ea/device-tree/#the-gbe-fixed-link)), and
they're applied always, not as part of the `switch` feature, because that's
what gives `eth0` a link on the primary jack at all.

## The switch is fully inspectable from a running stock unit

The vendor driver exports a raw register window plus per-port counters:

```
/sys/bus/spi/devices/spi0.1/port      rw   port selector (0-5 and 8; >5 clamps to 8)
/sys/bus/spi/devices/spi0.1/page_reg  rw   "0x01 0x00" style page/register selector
/sys/bus/spi/devices/spi0.1/value     r    reads the selected register
/sys/bus/spi/devices/spi0.1/mibs      r    full MIB counter block for the selected port
```

:::danger
Reading is harmless. **Do not write `value`** on a unit you reach over the
network, the path to it runs through this switch.
:::

## The port map, settled by measurement

Reading registers gets you partway:

```
page 0x01 reg 0x00  Link Status Summary = 0x24   -> ports 2 and 5 up
page 0x00 reg 0x5d  port 5 GMII override = 0x4b  -> forced link, 1000M, full duplex
```

But it was settled by a **controlled traffic test** rather than inference:
snapshot all ports, push ~4 MB out of the box, snapshot again.

```
port 5   dRxGood = 4,313,853     <- switch receives it from the SoC MAC
port 2   dTx     = 4,313,811     <- switch sends it out the jack
ports 0,1,3,4    zero
```

A 42-byte discrepancy across 4 MB is framing. That is direct proof, not a
correlation.

| Switch port | Role | Evidence |
|---|---|---|
| **5** | **CPU port** to the SoC e1000 | 4.3 MB delta inbound during the push; forced 1000/full override |
| **2** | primary rear RJ45 | 4.3 MB delta outbound during the push; link up with a partner |
| **1** | second rear RJ45, **isolated** | links and receives, but never forwards |
| 0, 3, 4 | unused | no link, no counters, no delta |
| 8 (IMP) | **not** the CPU port here | no link, all-zero counters |

Ports 0–4 all report the same integrated PHY (`0362:5f24`). They're the
BCM53125's five built-in PHYs, so **silicon presence cannot distinguish a routed
jack from an unrouted one.** Port 1 was identified by moving the cable.

:::caution[Counter caution]
These MIBs are cumulative, not clear-on-read (a port with no link holds its value
across repeated reads), but they **do** reset on reboot, and the recon unit
rebooted mid-investigation. Take a snapshot immediately before and after any
experiment rather than trusting older numbers.
:::

## The second jack is live but not bridged to the CPU

Moving the cable to the other RJ45 makes the unit **completely unreachable**, and
that isn't a dead port. While the cable sat there, port 1's counters told the
whole story:

```
RxOctets / RxGoodOctets : 1,455,777      TxOctets : 0
RxMulticastPkts         : 4,565
RxBroadcastPkts         : 224
RxUnicastPkts           : 23
```

4,812 frames averaging 302 bytes, ordinary LAN flood. So the PHY links, the port
receives, and the switch **transmitted exactly zero bytes out of it** while the
host never answered. The stock switch configuration isolates that jack from the
CPU port.

The vendor driver's register window won't confirm the mechanism, it returns
"Not Supported or Not Implemented" for the VLAN pages (`0x31`, `0x34`), so the
port-based VLAN map can't be read through it.

**This is the argument for the DSA work.** Without a switch driver the second
RJ45 is unusable, and no amount of `e1000` configuration changes that.

## Where the port to mainline stands

The vendor `spi-bcm53125` driver is out-of-tree. Mainline's equivalent is the
**DSA `b53` driver**, which does support the BCM53125 and does have an SPI
binding, so this is a *portable* subsystem: unlike the graphics stack.

It needs a board description. That is now a node in the board device tree,
`board/ea/common/kernel/arch/x86/boot/dts/ea-switch.dtsi`: the switch at SSP
chip-select 1 in SPI mode 3, ports 1 and 2 as `lan1`/`lan2`, and port 5 as the
CPU port with `ethernet = <&gbe>` pointing at the e1000. (It used to be C
platform data, which DSA treats as legacy and which silently needed the CPU
port's conduit filled in by hand.) b53 only binds when `S39ea-switch` loads it,
which it does with `ohc.switch=1` on the kernel command line.


**DSA attaches on hardware and carries traffic.** On 2026-10-28, an EA3 booted
through the durable kexec path with `ohc.switch=1` came up with
`found switch: BCM53125, rev 4`, `lan1`/`lan2` and `DSA: tree 0 setup`. switchd's
`br-lan` leased the box's address through `lan2`, and SSH reached it through the
switch. That happened on three consecutive boots (see below). The CPU port has
no `fixed-link`: DSA skips phylink for it, and firmware's forced 1000/full link
on port 5 holds, as `ea-switch.dtsi` expects.

The second jack works too. On a later boot of the same kernel, the one cable
was moved from `lan2` to `lan1`. `lan1` came up at 1 Gbps full duplex and was
the only forwarding port. The gateway answered pings through it, and SSH to the
box crossed it. That is the jack the stock firmware leaves isolated.

:::caution[Don't cable both jacks into one network]
With `lan1` and `lan2` both plugged into the same LAN, the box dropped off the
network at once, stayed unreachable after a cable was pulled, and needed a power
cycle. STP can only block that loop if BPDUs make it from one jack to the other,
and the unmanaged switch on the bench drops them (below). So keep the second jack
for a device of its own.
:::

### STP and the unwired IMP port (patch 0019)

switchd's `br-lan` runs STP, yet it never blocked a port, because no BPDU ever
reached it. With port 5 as the CPU port, b53 sets En_IMP_Port to `11`, dual-IMP
mode (Global Management Configuration, page 02h address 00h, reads `0xC2` on the
box). In that mode the switch traps the frames meant for the CPU, BPDUs
included, to the IMP port 8 when they come from a LAN port. They reach port 5
only from ports selected as WAN. On the EA3, port 8 is not connected.

Measured with the Mac sending BPDUs into `lan1` (2026-11-02):

| b53 config | BPDUs reaching the CPU in 15 s (1 sent per second) | `br-lan` root | `lan1`→`lan2` forwarding |
|---|---|---|---|
| stock | 0 | itself | yes |
| WAN Port Select = lan1+lan2 (page 00h, 26h) | 15 | the Mac | **no** |
| ingress mirror of `01:80:c2:00:00:00` to port 5 | 16 | the Mac | yes |

A WAN port sends all its traffic to the CPU only, so that route breaks the
bridge between the jacks. Patch 0019 takes the mirror route instead. It costs the
switch's only mirror, so `tc` mirroring on the ports is refused.

The rest of what the switch sends to the CPU goes to port 8 too: multicast
snooping copies, and all traffic of a port outside the bridge. Since v2 (the
version sent upstream after review), 0019 also mirrors whatever leaves port 8
to port 5. Port 8 gets Rx/Tx enabled, its link forced up and the disabled STP
state, so only frames for the CPU leave it. The egress mirror alone misses the
BPDUs of a bridged port, so both mirrors run.

The fix doesn't help on the bench network. The EA3 sends a BPDU out `lan2`
every 2 s, and none of them reaches the HC-800 on the same unmanaged switch, nor
the other way round. A switch that drops BPDUs hides any loop through it from
STP.

If DSA doesn't attach, the network init script falls back to DHCP on the master
interface and the primary jack works as before.

The feature is opt-in, enabled with `ohc.switch=1` on the kernel command line,
and deliberately so. A half-attached switch does not fail politely: once `b53`
binds, the SoC MAC becomes the switch's CPU port and expects tagged frames, so
if the ports then fail to come up the box drops off the network, which also
takes out the netboot RAM installer you would use to repair a bad rootfs. It
isn't needed to reach the network either, because the always-applied e1000 fixed
link gives `eth0` on the primary jack on its own.

## The CE5300 SSP is Quark's SSP (patch 0009)

The switch hangs off the CE5300's PXA-style SSP (PCI `01:0b.4`, `8086:2e6a`,
MMIO `0xdffe0a00`), driven by mainline `spi-pxa2xx`. That PCI id is shared with
the CE4100, so mainline takes it for a CE4100, which it is not. Patch
`board/ea/common/patches/linux/0009-spi-pxa2xx-ce5x00-ssp.patch` adds a
`CE5X00_SSP` type, as Control4's GPL kernel does. The type is picked when the SoC
host bridge at `00:00.0` is `8086:0c40`, so a real CE4100 is unaffected.

| | mainline CE4100 | CE5300 |
|---|---|---|
| Register layout (SSCR1 TFT/RFT, SSSR TFL) | 2-bit fields | Quark X1000's 5-bit fields |
| FIFO depth | 4 | 32 |
| Bit clock | SCR divisor | Quark's 24-bit `DDS_RATE` at `+0x28`, then SCR |
| Chip select | in SSSR[1:0] | in SSSR[1:0], like the CE4100 |

Four things in 0009 make it work. Each was found on the EA3 itself.

**1. The bit clock is Quark's DDS.** The rate is
`100 MHz × DDS_RATE / 2^24 / (SCR+1)`. Measured with `DDS_RATE = 1000`,
`SCR = 9`: 1024 bits took 1.74 s, against 1.72 s predicted. With
`DDS_RATE = 0` the SSP does not shift at all; it sits with BSY set. So CE5X00
falls through to the Quark cases everywhere, clock included, and the driver
writes `DDS_RATE` for it.

**2. CE5X00 is pxa25x-compatible.** Mainline's `pxa25x_ssp_comp()` lists the
CE4100 and Quark but not a new type, so the driver took CE5X00 for a part with a
receive-timeout register (SSTO) at `+0x28`. It wrote 1000 there at the start of
each transfer and 0 at the end. That is `DDS_RATE`: the first transfer worked
and the second found the clock stopped. **This was the long-running "kexec
wedge"** (`SSSR = 0x00001F14`, BSY stuck, `probe ... failed with error -22`).
It never had anything to do with kexec.

**3. The chip select lives in SSSR.** `write_SSSR_CS()` must keep CE5X00's chip
select bits too. Otherwise every status clear moves it back to CS0, and the
switch is on CS1.

**4. CEFDK leaves the SSP dirty.** On the way to the kernel CEFDK leaves
`DDS_RATE = 0` and about 25 stale words in the TX FIFO, which toggling SSE does
not clear. At probe, 0009 sets a clock briefly and drains the FIFO before the
first real transfer.

### The chip select drops between transfers

With the clock fixed, b53 still read `0xff`. The SSP's chip select is its frame
signal, and it releases whenever the TX FIFO runs dry, which is between any two
`spi_transfer`s. b53's SPI reads are a command transfer followed by a read
transfer, so the switch sees two separate frames. Driving the SSP by hand proved
it: the command and the read back to back returned RACK and chip id
`25 31 05 00`, and the same bytes split in two returned `0xff`. Control4's own
`spi-bcm53125` driver uses a single full-duplex transfer for exactly this
reason.

The fix belongs in the controller, not in b53. A GPIO chip select (`cs-gpios`)
would be the usual answer, but the CE5300's pin mux
(`ce5300_set_multi_function`) has no GPIO function on the SSP pins. So for
CE5X00 only, 0009 merges a message's transfers into one bounce-buffer transfer:
`optimize_message` builds the merged transfer, `prepare_message` gathers the TX
bytes, and `unprepare_message` scatters the RX bytes back. A message whose
transfers differ in speed or word size, or that asks for a CS change or delay in
the middle, is left alone.

### …and inside a transfer, if the FIFO runs dry

Merging closes the gaps between transfers, but the frame also ends if the TX
FIFO empties partway through one. spi-pxa2xx feeds the FIFO from its interrupt
handler one word at a time, and checks the status register before each word.
On the CE5300 a status read takes about 0.7 µs, so a word takes 1.5 to 2 µs to
queue. At the switch's 1.8 MHz a byte takes 4.4 µs to shift out. That margin
usually holds, but not always:

| 300,000 reads through b53, idle box | bad |
| --- | --- |
| chip id (page 02h, 30h, 32-bit) | 121 |
| PHY id (page 11h, 04h, 16-bit) | 7, 13 |
| port override (page 00h, 58h, 8-bit) | 23 |

The bad chip-id reads were `0xffff3125` and `0xff053125`: the first bytes, then
`0xff`, which is what the switch sends back once CS is gone. They came in
bursts, and a network stream into the box didn't change the rate (49 in
100,000). Dropping CS in the middle of a write is worse than a bad read: the rest
of the frame reaches the switch as a new command.

A bad PHY read also takes the port down for good. phylib treats any MDIO error
as fatal: it puts the PHY in `PHY_ERROR` and powers it down (`BMCR = 0x1940`),
and the port stays dark until something bounces it (`ip link set lan1 down/up`
brings it back). With phylib polling each PHY every second, a port eventually
loses that bet. This is what took `lan2` and then `lan1` down in the patch-cable
test.

The first fix (#131) wrote a transfer that fits the 32-entry FIFO straight
into it, with no status reads and local interrupts off, and left the interrupt
handler only the RX side. b53's longest frame is 10 bytes. That took the chip-id
reads from 121 bad in 300,000 to none, and the patch cable then held (see
below). But a long hammer still found rare bursts of bad reads, shifted rather
than cut: `0x3125ffff`, `0x25ffff25`, `0xc20001ff`, 73 in about 4.1 million.
SSDR writes are posted, and a timed test kernel showed that about one fill in
100,000 still stalls on the way, for up to 45 µs, with interrupts off. That is
ten bytes' worth of an empty FIFO.

So 0009 now stops the SSP's DDS clock (`DDS_RATE = 0`), queues every word, and
only then restarts the clock. With the clock stopped, a stalled write delays
the frame and can't cut it. The same boot ran both fills in turn, 1,000,000
chip-id reads per run:

| fill | bad reads | fills over 4 µs | longest fill |
| --- | --- | --- | --- |
| back to back (#131) | 1 | 2 | 42 µs |
| clock stopped | 0 | 5 | 41 µs |
| back to back (#131) | 4 | 40 | 45 µs |
| clock stopped | 0 | 0 | 3.4 µs |

A third clock-stopped run of 3,000,000 reads (15 million fills, two of them
stalled for up to 39 µs) had no bad reads either. No clock-stopped fill ever
lost a word (`TFL` checked after each one).

### How 0009 got there

Earlier versions of 0009 got the clock wrong in every possible direction. An
early version used `CE4100_SSP`, and every byte read `0xff`. Aliasing only some
of the Quark cases timed out. The version on main treated CE5X00 as a 10 MHz
SCR-only part with no DDS (PR #69), and PR #92 then flushed the FIFO without
bailing. Both rested on the belief that the CE5300 has no DDS, and that belief
came from the SSTO clobber in point 2: the register was being zeroed by the
driver, not missing. The pre-kexec register dump that seemed to show a live SSP
being wedged by the fat kernel's probe was the same clobber.

## Jack LEDs (patch 0021)

openHC gives every board's Ethernet jacks the same meaning as on the HC-250:
**yellow = link**, **green = link and activity** (on with a link, blinking off
with traffic).

The EA3's jack LEDs belong to the **BCM53125's LED controller**, not to the e1000
and not to the PHYs. The controller shifts each port's LED states out serially
(`LEDCLK`/`LEDDATA`) to the jack LEDs. With port 5 in use for the CPU, a port
has two LEDs. The registers are on page `0x00`:

| Reg | Name | What it does |
|---|---|---|
| `0x10`, `0x12` | LED function 0 / 1 | 16-bit word of functions: `1` LNK, `2` DPX, `3` ACT, `5` LNK/ACT, `7`–`9` SPD10M/100M/1G, `10`–`13` per-speed link+activity |
| `0x14` | function map | per port: use word 0 or word 1 |
| `0x16` | enable map | per port LED enable |
| `0x18`, `0x1a` | mode map 0 / 1 | per port: off, on, blink, auto (both bits set) |

A port shows the functions set in its word **highest bit first**: LED 0 is the
highest set bit, LED 1 the next. So the order of a port's LEDs fixes which
pairs of functions are possible: activity (bit 3) can only sit in front of
link (bit 1). The mode is per port, so a single LED cannot be switched on or
off by itself.

Stock firmware never programs any of this: nothing in Control4's kernel, init
scripts or LED daemons touches these registers, so stock runs on the strap
defaults. Mainline b53 doesn't either.

Patch 0021 adds LED support to b53, for chips flagged as having this
controller (the BCM53125 only). The `leds` node of a user port in the board DT
(`ea3.dtsi`) becomes LED class devices
(`b53-<tree>.<switch>:<port>:<led>:<color>:lan`, e.g. `b53-0.0:02:0:green:lan`)
that the netdev trigger offloads to the switch. A request is accepted only if
the port's LED order can show it and a function word can hold the port's new
word: one that already does, else an unused one, else one only ports without
LED nodes use (they then show the same functions; on the EA3 those ports are
unwired). A word another described port uses is never rewritten. There is no
brightness or blink control of a single LED: the mode maps are per port.

`S42port-leds` sets yellow LEDs to `link` and green ones to `link rx tx` at
boot: LNK/ACT (bit 5) on LED 0 in front of LNK (bit 1) on LED 1. With
`ohc.switch=1` off, b53 is not loaded and the LEDs stay at the strap defaults.

### EA1: a PHY, not a switch

The EA1 (v1/v2, not the PoE board) has no switch: its jack LEDs are the LED
pins of an RTL8211E behind the e1000, green on LED0 and yellow on LED1. Its
yellow blinked because of the PHY's EEE LED mode, not because of the LED
setup. See [the EA1's PHY](/ea/device-tree/#the-ea1s-phy-patches-0022-0024).

## Hardware test, 2026-10-28

The EA3 at 10.0.0.113 ran a one-shot kexec boot of the CI kernel from this patch
(`aef67ed`) with `ohc.switch=1`, three times in a row. The eMMC kernel slot was
never written.

```
pxa2xx_spi_pci 0000:01:0b.4: SSP type CE5X00
b53-switch spi92.1: found switch: BCM53125, rev 4
b53-switch spi92.1 lan1 (uninitialized): PHY [dsa-0.0:01] driver [Generic PHY] (irq=POLL)
b53-switch spi92.1 lan2 (uninitialized): PHY [dsa-0.0:02] driver [Generic PHY] (irq=POLL)
DSA: tree 0 setup
b53-switch spi92.1 lan2: Link is Up - 1Gbps/Full - flow control rx/tx
```

b53 bound on all three boots. On the first boot the box got no address, and
that turned out to be the init scripts:

- switchd's `br-lan` runs STP, so `lan2` only forwards after 2 × forward_delay,
  at 36 s. S40net's DHCP had given up 4 s earlier.
- It then unbound b53, and that doesn't undo b53's switch setup, so plain `eth0`
  got no lease either.

Both are fixed in S40net (PR #110). With that fix, boots 2 and 3 leased
10.0.0.113 on `br-lan` through `lan2`.

:::note[Status]
b53 works on the durable kexec boot, and both jacks carry traffic. The switch
stays opt-in with `ohc.switch=1`, which S00kexec now carries across the kexec
(PR #110). switchd's `vlan_filtering` call needed the bridge built with
`CONFIG_BRIDGE_VLAN_FILTERING` (PR #121). STP now receives BPDUs (patch 0019),
and the SSP no longer drops CS partway through a frame (0009).
Still open:

- one cable from `lan1` to `lan2` took minutes to link. When it did, a PHY read
  failed and every register read failed after that until a power cycle. The
  failed read and the dark port are explained above. Why the reads after it
  kept failing is not. The switch's SPI port recovers from every truncated
  frame tried (`60`, `61 ff`, `60 f0`, a lone fast-read opcode, ...), and
  disabling the SSP empties its TX FIFO, so neither is the cause. Retried on
  2026-11-03 on a RAM boot of the #131 kernel: the jacks linked within seconds,
  STP blocked `lan2`, and the loop ran for about 20 minutes, `lan1` bounced
  once, with no PHY error and no wedge. There was one spontaneous `lan2`
  down/up;
- how stock firmware gets a nonzero `DDS_RATE`.
:::
