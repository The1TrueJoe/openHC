---
title: The bitstream with holes in it
topic: IO
summary: The IO Extender's NAND is written with 1-bit ECC stored inverted at a nonstandard offset. Read it with the wrong mode and JFFS2 hands you zeros without complaining.
description: The IO Extender's FPGA load path, the NAND ECC layout underneath it, and the IR register map.
sidebar:
  order: 11
  label: The bitstream with holes in it
---

The IO Extender's four RS-232 ports and eight IR outputs live inside a Xilinx
FPGA that powers up blank. Until a bitstream is clocked into it, none of that IO
exists.

The configuration pins share balls with EMIF address lines. A pin-mux register
has to be flipped for the duration of the load and put back afterwards, or the
data never reaches the part at all. With the mux handled, the FPGA configures
and the serial ports appear as stock 16550As.

## The version register tells you whether it took

A configured part reads `0x0400` with DONE high. A part that did not configure
reads `0x8000` with DONE low, and the load raises no CRC error on the way
there. Checking DONE and the version register is the only way to know, because
the load itself reports success either way.

## The NAND underneath is written with 1-bit ECC, inverted

The bitstream lives on the unit's own NAND, behind JFFS2. The stock device tree
declares 4-bit hardware ECC. The flash is not written that way.

Recomputing the spare-area bytes from a raw dump shows **1-bit** ECC, stored
inverted, at a different offset from the default layout. Every sector matches
once the bit order is right, and nine of them carry a genuine single-bit flip
that the correct ECC corrects cleanly.

Read in the wrong mode, none of those flips get fixed. One of them lands in a
JFFS2 node holding part of the bitstream. JFFS2 sees a bad data CRC and does
what a filesystem should: drops the node and reads that range as a hole. Holes
read as zeros.

So `cat` succeeds. `md5sum` succeeds. The file is the right size. 1,082 bytes
of it are zeros, and the FPGA is handed a bitstream with a gap in the middle.

The same misread explains a second symptom on the same unit. Stock U-Boot keeps
its bad-block table in the last two blocks, written with 1-bit ECC. A kernel
using 4-bit cannot read it, so it writes its own, which U-Boot then cannot read,
so it writes its own. Every boot, forever.

One device-tree property covers both.

## The IR register map

The stock driver ships no source. It does carry debug strings that name every
register it writes: *output enabled*, *carrier period*, *watermark*, *repeat
count*. Laid over the block's register window those names resolve the map:

| Offset | Register |
|---|---|
| `+0x00` | **output enable**, bit n = jack n+1 |
| `+0x02` | carrier period, 50 MHz clocks |
| `+0x04` | control: bit 15 GO, 14 infinite, 13 enable, 4 to 12 FIFO watermark, 0 reset |
| `+0x06` | repeat count, `count << 9` |
| `+0x08` | FIFO, write-only pulse and space stream |
| `+0x0a` | repeat start |
| `+0x0c` | repeat end, written as `end - 1` |
| `0x3e` | inverted / no-carrier, shared by both engines |

The register at offset zero is the gate. With no bit set, the block accepts a
code, clocks it, clears GO and drives nothing, because no jack is enabled.

With the gate open the rest measures cleanly against a learner. The carrier is
50 MHz divided by the period register, exact from 50 kHz to 100 kHz. The FIFO
holds a whole code. An NEC frame comes back from the learner at 38000 Hz to the
hertz.
