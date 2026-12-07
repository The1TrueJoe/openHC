---
title: Four machines, four installs
topic: Install
summary: An EA wants a bzImage in an Intel container at a raw eMMC offset. The CA-1 wants three files on a FAT partition. Writing one board's install to another does not fail cleanly.
description: What installing openHC actually writes on each machine, and how a board is identified before anything is written.
sidebar:
  order: 10
  label: Four machines, four installs
---

The install paths on these boards are mutually destructive. There is no common
format, no common location, and no common bootloader to tell.

| Board | What gets written | Where |
|---|---|---|
| EA family | bzImage wrapped in an Intel container, plus an MFH item | raw eMMC offset, then the boot SPI-NOR |
| CA-1 | `zImage`, a DTB and `boot.scr` | the eMMC's vfat partition |
| HC-800 | two files and a text edit | an ext3 partition and `menu.lst` |
| IO Extender | kernel and rootfs images | NAND, through the stock U-Boot's partitions |

An EA image written to a CA-1 does not fail cleanly. So nothing is written until
the board has identified itself.

## Three places a board says what it is

A unit is identifiable from every state it can be in, and the evidence is
different in each:

- **running stock Control4:** `/proc/c4board` carries `type` and `revision`,
  decoded from the GPIO straps
- **running openHC:** its own `board.env`
- **sitting at the bootloader with no operating system:** the CEFDK banner's
  `Board : Type N, Rev M` line, which is printed before anything else happens

The type and revision pairs come from units that have actually been read. Where
a variant has never been on a bench, its ids are absent rather than
interpolated, and detection reports the ambiguity. An ambiguity costs a
question. A guess writes the wrong image to someone's board.

## The EA install never interrupts the boot

Two properties combine into an install that needs no serial cable and no button.

The stock vendor image has root over SSH, a writable rootfs, and access to every
region the bootloader reads at the next power-on. And on the EA-3, the CEFDK
autoscript item is consulted earlier in the boot than the verifying path is, so
a stored script runs at every power-on with no host attached.

So the install writes what the bootloader will find next time, from inside the
running vendor system, over the network.

It happens in two stages for a reason. The first stage writes the kernel and an
initramfs and reboots into RAM. The second stage writes the rootfs to p1 and
reboots into that. The destructive write therefore happens while the system is
running from RAM rather than from the filesystem it is replacing.

## What stays manual

The ID button. Nothing in software can press it.

And the first boot on any board that has never booted. Every one of the proven
boards produced at least one failure that appears only on silicon: a cache that
needed flushing, an interrupt domain that was never created, a file operation
flag that only matters at `open()`, a pin muxed to a peripheral the board does
not populate. A first boot gets a serial console attached.
