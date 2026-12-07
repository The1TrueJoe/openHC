---
title: The page that wrapped on itself
topic: Flash
summary: Linux reads this S25FL127S's SFDP table and concludes it takes 512-byte page programs. The chip takes 256. Every program folds in half and reports success.
description: A writable boot SPI-NOR on the EA, the SFDP page-size misread underneath it, and why kexec makes a bad header survivable.
sidebar:
  order: 12
  label: The page that wrapped on itself
---

An in-place install and a software return-to-stock on the EA both need the boot
SPI-NOR writable from Linux. The stock image sees it read-only as `nmyx25`.

The chip hangs off the CE5300's dedicated boot-flash controller, PCI
`8086:08a0`. That is a separate block from the pxa2xx SSP at `b,4` that the
BCM53125 switch rides, so it needs its own driver. `spi-ea-ce5xx` is a
mainline-API port of Intel's out-of-tree `ce5xx_spi_flash.c`, rewritten against
`spi-mem` so the in-tree `spi-nor` driver detects an S25FL127S by JEDEC id.

That gets a 16 MB `mtd0` whose reads match a known-good backup byte for byte,
and whose erase clears a 64 KB block to all `0xff`.

## Program is a different path from erase

`spi-nor` mis-reads this part's SFDP parameter table. It concludes the chip
takes **512-byte** page programs with **4-byte-address** opcodes. The real
S25FL127S on this board programs **256 bytes** a page.

So `spi-nor` hands down a single 512-byte `PAGE_PROGRAM_4B`. The chip wraps it
at its own 256-byte page boundary and the back half of the buffer lands on top
of the front half. The result is a clean `-0x100` fold: the first 256 bytes of
each page hold what should have been in the second, and the second half is
gone.

The program completes. No error is raised, WIP clears normally. It simply wrote
something else.

Erase and read have no page granularity to get wrong, which is why they look
perfect on a part that cannot program correctly.

The fix belongs in the controller's `exec_op`, where the opcodes go out:

- fold the 4-byte opcodes back to 3-byte, `0x12` to `0x02` (page program),
  `0xdc` to `0xd8` (64 KB erase), `0x13` to `0x03` and `0x0c` to `0x0b` (read,
  fast read), and drop to 3 address bytes, which is all a 16 MB part needs
- split every program on the chip's 256-byte page boundary, re-issuing `WREN`
  and waiting for `WIP=0` between chunks, so one operation as far as `spi-nor`
  is concerned becomes however many 256-byte-aligned writes the chip wants

## Why a bad header is still survivable here

The structure at risk is the Master Flash Header at `0x80000`, the item table
CEFDK reads to find what to boot. It is SHA-256 protected, and the native
recovery button does not rewrite it. A bad write there is normally the case
that needs a clip onto the flash.

It is survivable on these boards because of one property of how openHC starts a
kernel. `kexec` is a soft load and never reads the MFH. CEFDK consults the
header on a cold boot; `kexec` jumps into a kernel already in RAM.

A board with a corrupt header therefore still has a running kernel, still has
the writable `mtd0`, and can `kexec` into a working kernel without CEFDK ever
looking at the broken structure. `ohc-restore restore-mfh` rewrites the block
from the 16 MB backup, erase then write then read-back verify, and only then
does a cold reboot find a valid header.

Every write `ohc-restore` performs is erase, write, read back and verify. On
this part a successful return from a program proves nothing.
