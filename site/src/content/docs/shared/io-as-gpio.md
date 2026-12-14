---
title: IO as GPIO
description: The IO microcontroller behind a standard Linux gpiochip, described by the board's firmware (device tree or ACPI) and bound as a serdev device or a line discipline, and what userspace sees.
sidebar:
  order: 2
---

The relays and contacts on a Control4 controller do not hang off the SoC. They
hang off a companion microcontroller reached over a host UART, speaking the
[DLE/STX protocol](/shared/io-mcu/).

The obvious way to use that is a daemon that owns the port and offers an API.
openHC started there, and it works, but it makes every consumer a client of
*our* daemon. Nothing else on the box can close a relay. `gpioset` cannot.
Home Assistant's stock GPIO integration cannot. Every integration has to be
written against openHC specifically.

So the protocol moved into the kernel. `gpio-ohc-iomcu` presents the relays and
contacts as a **standard `gpiochip`**:

```console
# gpiodetect
gpiochip0 [gpio_ich] (50 lines)
gpiochip1 [ohc-iomcu] (8 lines)

# gpioinfo ohc-iomcu
gpiochip1 - 8 lines:
	line   0:      "relay1"       output
	line   1:      "relay2"       output
	line   2:      "relay3"       output
	line   3:      "relay4"       output
	line   4:    "contact1"        input
	line   5:    "contact2"        input
	line   6:    "contact3"        input
	line   7:    "contact4"        input

# gpioset $(gpiofind relay1)=1
# gpioget $(gpiofind contact1)
0
```

`iod` is now a **layer on top of this**, not a replacement for it. It still
provides the MQTT surface, the retained state, the settings and the config GUI,
but it reaches the hardware through `/dev/gpiochipN` like anything else would.

**There is no longer a fallback.** iod used to carry its own DLE/STX
implementation for boards whose kernel had no driver, and that path is gone: two
implementations of one wire format drift apart, and the second one is always the
one nobody tests. If the driver has not bound the part, iod says so and serves
capabilities, and no relay or contact works, which is the truth, and better than
a daemon quietly fighting the kernel for the same UART.

## The whole chain

```
       relays, contacts                    the hardware
              │
      DLE/STX over a UART
              │
   gpio-ohc-iomcu  (serdev or ldisc)       the kernel owns the protocol
              │
      /dev/gpiochipN                       standard, and open to anything
        │          │
   gpioset       iod                       a client, like any other
                   │
                 MQTT                      the IO surface
                   │
        ┌──────────┴──────────┐
   config GUI          Home Assistant      both speak the same topics
```

Each layer is replaceable and none is privileged. `gpioset` and iod are peers.
The config GUI has no special access, it is an MQTT client, and its commands
are the ones an automation would send.

**iod does not hold the lines.** It requests, acts and releases for every
operation, exactly as `gpioset` does. A daemon that claimed `relay0..3` for its
lifetime would make every external tool fail with `EBUSY`, and the box would be
no more open than when a daemon owned the serial port.

## Numbering follows the panel

Line names, MQTT topics, the GUI and the serial WebSocket path all count from
**1**, because that is what is printed on the back of the box. Zero-based
indices survive only where they are genuinely offsets: the gpiochip line
offset, and the selector on the wire. See [How IO is named](/shared/io-naming/)
for the convention this is part of, and which boards meet it.

A topic numbered `0` is rejected rather than quietly treated as the first
device. Nothing is labelled 0, so a client sending it has almost certainly
assumed zero-based, and driving relay 1 for it would be the worst available
answer.

## Bound by firmware

Every board with an IO microcontroller describes it, with what sits behind it,
as a `control4,io-mcu` node. How the driver reaches the UART depends on the
UART.

**serdev (the HC-800).** `serdev` is the kernel's way for a driver to claim a
UART instead of leaving it to userspace: a firmware node under the port says
"there is a thing on this port", and the driver binds it at boot. The UART has
no `/dev/ttyS*` of its own then.

**A line discipline (the EA family).** The EA's UARTs are ports of one PCI
function (`8250_pci`), and serdev can only put a child under the function's
node, which it would hang on every port, the console included. So the node sits
at the root of the device tree, and at boot `S11ohc-iomcu` runs
`ldattach 29 /dev/ohc/io-mcu` (the board's udev rule names `ttyS1`). The line
discipline hangs a device carrying the node off the tty and runs the same code
as the serdev path. `ttyS1` stays a tty, but with the discipline attached it
has no read or write. iod's MCU reset rebinds with `TIOCSETD` (N_TTY, then 29),
and `restore` attaches it itself in boot-init, which has no udev.

```dts
/ {
	io_mcu: io-mcu {
		compatible = "control4,tm4c1231d5-io-mcu", "control4,io-mcu";
		current-speed = <460800>;
	};
};

/* in ea3.dtsi */
&io_mcu {
	control4,relays = <1>;
	control4,contacts = <1>;
	control4,ir-outputs = <6>;
	control4,ir-blaster;
	control4,ir-receiver;
	control4,uarts = <3>;
};
```

**The HC-800: an ACPI table.** Its BIOS describes the UART the part is on
(ttyS3, `\_SB.PCI0.SBRG.UAR4`, a PNP0501 at 0x2E8 on IRQ 10) and nothing behind
it, so openHC adds the child in `board/hc800/acpi/ssdt-iomcu.asl`, loaded from
the front of the initrd as an ACPI table upgrade. `_HID "PRP0001"` with the same
`compatible` and properties in `_DSD` makes it the identical binding, read by
the identical driver code.

Why not the HC-800's device tree, which names its GPIO and LEDs? A device is
described where its parent is, and this UART's parent is ACPI. Moving the UART
itself into the tree would cost its interrupt: on an x86 box whose interrupts
belong to ACPI a tree-described UART is timer-polled, roughly every 8 ms, and a
16550A at 115200 fills its 16-byte FIFO in under 2 ms, so every IR capture
would overrun. The EA's UARTs are tree nodes and polled already (their
interrupt never fired under openHC), so there the tree is the natural home.

At bind the driver starts the part's application from the TI bootloader if it
has to (see the [protocol page](/shared/io-mcu/)), identifies it, and registers
the gpiochip, one lirc device per emitter plus the receiver, and a
`/dev/ttyOHC<n>` per MCU-routed serial port.

A reset is recovered by binding again, never in place. A pulse on `io_reset`
leaves the MCU in the bootloader, and under a bound driver the contact poll's
next frame reaches it before any knock could, after which it answers nothing
(measured). So iod's `POST /api/io/mcu/reset` unbinds the device, pulses the
line and binds it again, and the bring-up above runs first. While a part is
silent the contact cache is dropped, so reads fail rather than repeat the last
answer.

## Where iod gets the counts

The driver publishes what its firmware node declared at probe, before the part
has even answered:

```
/sys/class/ohc/iomcu/relays  contacts  ir_out  ir_blaster  ir_in  uarts
/sys/class/ohc/iomcu/port    baud      online
```

iod reads its relay, contact, IR and serial counts from there, so there is
exactly one copy of them, in the firmware. `online` separates "this board has
four relays and the part is not answering" from "this board has no relays". A
driver that has not bound means the board declares nothing, and iod's diagnosis
points at the firmware node and dmesg.

The IO Extender has no microcontroller, and the same rule holds there: iod
counts the `relay1..N` / `contact1..N` lines its device tree names and the
`openHC IR out N` lirc devices its IR driver registers. No board's `board.env`
says anything about IO: iod tells the backends apart by what the kernel
registered (see [hardware from the kernel](/shared/hardware-from-the-kernel/)).

## What each board actually gets

| Board | Relays | Contacts | Lines on the chip |
|---|---|---|---|
| HC-800 | 4 | 4 | 8 |
| EA3 | 1 | 1 | 2 |
| EA1 | 0 | 0 | **none: IR and serial only** |
| CA-1 | n/a | n/a | no IO microcontroller at all |
| IO Extender V1 | 8 | 8 | native SoC GPIO; this driver is not involved |

The EA1 is worth calling out. It has an IO microcontroller, and it has no relays
or contacts, its IO is two MCU-routed UARTs and the IR jacks. The driver
registers no gpiochip for a part with no lines, but still brings up the IR
emitters, the receiver and `/dev/ttyOHC0..1`. The EA1's win from moving this
into the kernel is not GPIO; it is the IR and serial work.

## Two details that are not obvious

**There is no SET opcode.** The firmware offers only `RELAY_GET` and
`RELAY_TOGGLE`, so the driver reads first and toggles only on a mismatch. That
is not tidiness: `gpiod_set_value()` is expected to be idempotent, and a
toggle-only implementation would invert a relay every time something wrote the
value it already had: including a retained MQTT message replayed on a broker
reconnect.

**Contacts have no notification.** The protocol has no unsolicited push for
them; the host polls. The driver does that once, on a work queue, and serves
reads from the cache. Doing it in the kernel is the point: five clients asking
"is the door open" become five cached reads instead of five round trips down a
UART that answers one question at a time.

## The chip refuses to appear for a dead microcontroller

The driver identifies the part before registering anything. If the MCU does not
answer, the device stays bound (and `/sys/class/ohc/iomcu/online` reads 0) but
**no gpiochip is created**.

That is deliberate. A gpiochip standing in for a microcontroller that is not
talking is a chip whose every read is a lie, and it would be indistinguishable
from working hardware right up until somebody trusted a contact.

:::caution[A wedged microcontroller is a real failure mode]
A malformed IR payload has been observed to stop the part answering *anything*:
relays, contacts, identify, and it does not recover on its own, through a
detach and re-attach, or through a reboot. Pulsing the documented reset GPIO did
not revive it either, at either polarity. But that pulse went in under a bound
driver, which leaves the part in a bootloader it can no longer talk to (above),
so it is worth trying iod's reset before reaching for the power. The recovery
that is known to work is a power cycle. See the
[IO microcontroller page](/shared/io-mcu/) for what triggered it.
:::

## IR: one lirc device per emitter

The same driver registers the IR side through `rc-core`, so the jacks and the
front blaster are ordinary lirc devices and `ir-ctl` works without going through
iod at all.

**Every emitter gets its own node**, and each one is named:

```console
# for d in /sys/class/rc/rc*; do
>   printf '%s\t%s\n' "$(basename $d)" "$(sed -n 's/^DEV_NAME=//p' $d/uevent)"
> done
rc0	openHC IR out 1
rc1	openHC IR out 2
rc2	openHC IR out 3
rc3	openHC IR out 4
rc4	openHC IR out 5
rc5	openHC IR out 6
rc6	openHC IR front blaster
rc7	openHC IR front receiver

# ir-ctl -d /dev/lirc6 --send=power.txt      # out of the front blaster
# ir-ctl -d /dev/lirc7 --receive             # what the front receiver hears
```

:::note[`ir-ctl` is not in the image]
The nodes are standard, so the standard tools work, but `v4l-utils` needs a C++
toolchain the HC-800 image does not build, and forcing one on for a debug
utility is a poor trade. iod drives lirc directly with the same ioctls. Install
`v4l-utils` on any board whose toolchain has it, or use `ir/N/send` over MQTT.
:::

The alternative was one device plus `LIRC_SET_TRANSMITTER_MASK`, and it is worth
saying why that was rejected. The mask makes the output port a **mode** rather
than an address: a caller sets it, then transmits, and a second process that
sets the mask in between silently redirects the first one's code to the wrong
jack. Choosing the port by choosing the device removes the window entirely,
which the hardware allows, because the firmware carries the output mask in the
same frame as the durations. There is no port state on the part to preserve.

It also stops the receiver from advertising that it can transmit. Only the
emitters get `tx_ir`, so a client that opens the receiver and tries to send gets
an honest `ENOTTY` instead of radiating out of jack 1.

### The numbers are stable in practice, not by construction

Worth being precise, because "use the name" can sound like hand-waving. The
driver registers its devices from a single work item in a fixed order: out 1
through out N, the blaster, then the receiver, so their order relative to each
other never changes. What is not ours to fix is the **base**: rc-core allocates
the first free minor from one IDA shared by every rc driver in the kernel, and a
driver cannot ask for a particular number. Plug in a USB IR receiver that probes
first and every one of ours shifts by one.

So the fix is a stable *path*, which is what `/dev/ohc/ir/*` is: see
[How IO is named](/shared/io-naming/). iod does not use those symlinks to *find*
anything: it reads `DEV_NAME` from sysfs, which is true whether or not udev ran,
and reads the links only to report the friendlier path.

## Still to come

- **MCU-routed serial as real ttys** on the EA family, the way `n_gsm` creates
  `/dev/gsmtty*`. Irrelevant on the HC-800, whose two RS-232 ports are host
  16550As, and genuinely valuable on EA, where those ports currently have no
  device node at all.
- **Contact interrupts**, so a `gpiomon` on a contact reports edges rather than
  the caller polling a cache that is already being polled.

## Two failures worth remembering

Neither produced an error message anywhere.

**The autobaud knock has to go first.** Asking "is the application up?" with a
FIRMWARE_VERSION frame before the `55 55` spoils the TI bootloader's autobaud,
and the knock after it then gets no ACK at all. Measured on an HC-800 held in
its bootloader by `io_reset`: frame first, silence; knock first, `00 cc`. A
running application answers the same knock with an AUTO_BAUD_RESP frame, so one
knock tells the two apart.

**serdev opens a port with hardware flow control on.** Nothing drives CTS on
these boards, so a driver that does not clear it transmits nothing, forever, and
the part looks dead. `serdev_device_set_flow_control(serdev, false)` at probe.
