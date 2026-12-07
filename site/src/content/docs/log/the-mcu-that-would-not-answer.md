---
title: One microcontroller, six boards
topic: IO
summary: Every EA's jacks hang off a TM4C1231D5 running one firmware image. Six board profiles sit at file offset 0x1fec, picked at runtime from an analogue strap.
description: The EA family's IO microcontroller, its host protocol, and the profile table that serves six boards from one image.
sidebar:
  order: 6
  label: One microcontroller, six boards
---

The EA family's IR jacks, relays, contacts and combo serial ports do not hang
off the SoC. They hang off a TI Tiva **TM4C1231D5**, a Cortex-M4F with 64 KB of
flash, reached over a host UART at `0x2f8`.

From Linux's point of view there is nothing there. No `/sys/class` entries, no
device nodes, no GPIO lines. A serial port and an undocumented protocol.

## The host link is 460800, and the firmware says otherwise

The application image contains the constant `115200` nineteen times, sitting
immediately after the UART0, UART5 and UART7 base addresses.

Those are the bauds of the MCU's own user serial ports, the combo jacks on the
back panel. The host link on UART0 runs at **460800**.

The failure mode is what makes this expensive. The bootloader autobauds, so it
syncs to whatever speed the host opens with. A host at the wrong speed gets
silence rather than garbage at some other rate, and silence is
indistinguishable from an unpopulated part.

The vendor's own daemon does it in the right order, visible with its logging
turned up:

```
Opening (/dev/ttySIO).
Set UART Speed (115200).        <- initial open only
STATE_MACHINE :: Set State from Unknown to bootloader
Set UART Speed (460800).        <- everything after this
```

## It powers up in the bootloader

The MCU comes up in the TI serial bootloader and has to be told to run the
application. The sequence is plain TI bootloader protocol:

| Step | Bytes out | Reply |
|---|---|---|
| 1. pulse `io_reset` low then high | | MCU enters bootloader |
| 2. autobaud | `55 55` | `00 cc` (ACK) |
| 3. PING | `03 20 20` | `00 cc` |
| 4. GET_STATUS, optional | `03 23 23` | `00 cc` + `03 40 40` |
| 5. RUN app at 0x1000 | `07 32 22 00 00 10 00` | **none, by design** |
| 6. autobaud the app | `55 55` | `10 02 d7 ...` |

Two properties of that exchange are easy to miss. `COMMAND_RUN` takes its
address big-endian and is never acknowledged, because the MCU has already
jumped by the time an ACK could go out. The vendor's own flasher passes `0` for
the wait-for-ack argument on this command and `1` on every other one.

And the host must ACK any packet the MCU sends. An unacknowledged `GET_STATUS`
reply desyncs the bootloader, after which every later command is silently
ignored.

## What the firmware implements

A sweep of all 256 opcodes against live application 1.0.36 finds only these
answering:

| Request | Reply | Payload | Meaning |
|---|---|---|---|
| `0x24` | `0x25` | `c4:io_processor:c4-ir02` | product name |
| `0x34` | `0x35` | `1.0.36` | firmware version |
| `0x54` | `0x55` | `00 00` | relay state |
| `0x74` | `0x75` | `00 00 00 00` | contact state, a u32 bitmask |
| `0xa1` | `0xa4` | `01` | UART send, ready for data |
| `0xd2` | `0xd7` | `00 07 <u16>` | autobaud measurement |

`CAPABILITIES_GET` is not implemented, so a host cannot ask the device what it
has. The product string `c4-ir02` fits: a minimal IR-focused build.

The startup frames are a free hardware census. The application sends one
unsolicited `UART_RECEIVE` per user serial port, so an EA1 announces exactly
two:

```
10 02 a2 00 00 00 02 00 00 5c     port 0
10 02 a2 01 00 00 02 01 00 5a     port 1
```

An EA3 sends three. It is the cleanest non-invasive way to count user serial
ports on any of these boards.

## Six board profiles in one image

`.flash.config` maps ea1, ea3 and ea5 to the same firmware pair. The table is
at file offset `0x1fec` with a `0x4a4` stride: six board profiles, selected at
runtime.

The decode hinges on one bit. Each IR output descriptor carries a pin-mask
word, and bit 8 means this channel is populated on this board. Read without it,
the six blocks look like reorderings of the same data. Read with it, the counts
land on physical hardware:

| block | IR outputs | user UARTs | board |
|---|---|---|---|
| 2 | 5 | 2 | **EA1**, 4 rear jacks plus 1 internal blaster |
| 3 | 7 | 3 | **EA3**, 6 rear jacks plus 1 internal blaster |
| 0, 1, 4, 5 | 9 | 2 | EA5 / TR1 / amp1 |

Relays and contacts come out of the same table, from two four-pin groups where
bit 8 means the same thing. The EA1 populates none of the eight, and an EA1 has
no relays and no contacts. The EA3 populates exactly one from each group, and
an EA3 has one relay and one contact. The nine-output blocks populate all
eight, which is the HC-800 and HC-250 complement of four and four.

What the table does not settle is which group is relays and which is contacts.
Both are four wide, and nothing in the descriptor distinguishes an input from
an output.

## The strap that picks the block

The vendor reads an analogue board-ID strap into the MCU's ADC. Five
conversions run as a settle-and-discard loop: the scratch word is overwritten
by every read and nothing sums it, so only the fifth reaches the arithmetic.
The averaging is in hardware, through `ADCHardwareOversampleConfigure(ADC0, 8)`.

The arithmetic is `id = adc / 250` with rounding, and the id indexes the block
directly, multiplied by the `0x4a4` stride at 21 separate sites in the image.

On a 12-bit ADC against 3.3 V that fully determines the mapping:

| block | ADC counts | volts on PB4 | board |
|---|---|---|---|
| 2 | ~500 | ~0.40 V | EA1 |
| 3 | ~750 | ~0.60 V | EA3 |

Those voltages are derived from the arithmetic. No meter has been on PB4.

## IR in both directions

`IROUT_SEND` does almost no conversion: a six-byte header, then raw Pronto/CCF
words passed straight through, big-endian. Burst durations are carrier periods
rather than microseconds.

This frame emits 38 kHz IR on output 1 of a live EA1:

```
TX 10 02 66 11 00 00 16 01 00 00 01 00 01 00 00 00 6d 00 02 00 00 01 57 00 ac 00 16 00 16 d1
RX 10 02 68 11 02 ... 00     IROUT_STATUS, status 0
```

Capture confirms the same unit derivation from the other direction. Against a
real NEC remote, 40 frames, all checksums good:

```
0515 | 0001 8156 00aa 8016 0016 8014 003f 8016 0016 ...
^^^^   carrier period = 1301 ticks
       M342  S170  M22  S22  M20  S63 ...
```

`342 periods / 9 ms` is 38000 Hz exactly, and the cells decode as textbook NEC:
a 9.0 ms and 4.47 ms leader, then 0.58 ms marks with 0.58 and 1.66 ms spaces.
NEC specifies 9.0/4.5, 560 µs and 1690 µs.

One opcode on the capture side is named misleadingly. `IRIN_SET_CAPTURE_TO_INIT`
is not an arm. It resets capture state and zeroes the input pin mask, so
issuing it repeatedly disables capture continuously.

## Contacts are polled, never pushed

Measured on a live EA3 by shorting the input and watching both edges: the
bitmask is one bit per contact, and a closed contact reads 1.

The MCU does not volunteer contact changes. In a 45-second window with the
contact held closed, not one unsolicited frame appeared. The vendor's
`ioserver` re-reads only when its director asks for a MIB, one to two minutes
apart.

A host has to run its own poll loop and derive edges by comparison. Waiting for
an event will never fire.

## Silicon facts that fail silently

Each of these produces firmware that dies with no diagnostic.

- The part is 64 KB flash and 24 KB SRAM, not the 256 KB and 32 KB of larger
  TM4C123 parts. A linker script with the bigger numbers puts the stack pointer
  past the top of real SRAM, and the firmware hard-faults on its first push.
- This part has no PWM module. The IR carrier comes from a general-purpose
  timer's capture/compare pin.
- GPIO AHB apertures are unmapped at reset until the matching bit is set in
  `SYSCTL_GPIOHBCTL`. A UART muxed through an AHB aperture without it never
  comes up: reads return zero, writes vanish, nothing errors.
- The bootloader does not set VTOR, so an application at `0x1000` relocates its
  own vector table.
- A complete vector table is 123 entries. A short one does not fault.
  Peripheral interrupts vector into whatever code follows it in flash.

The package is settled by the image rather than by inspection. A ten-entry
descriptor table assigns every channel to a pin, and all ten land on the
documented CCP0 pin for their own timer. Channel 2 uses `PB6`, which exists on
the PM package and not on the PZ.
