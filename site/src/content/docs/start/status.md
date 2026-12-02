---
title: Board status
description: What runs on which board today, and what each claim is based on.
sidebar:
  order: 1
---

Eight board profiles exist in the tree. They are at very different stages, and
the difference between "builds" and "booted on real silicon" is the only
distinction that matters when you are about to write something to a device.

:::note[All eight build, and that is newer than it sounds]
Until 2026-09-10 only the hc800 actually produced an image. The other seven each
failed for a different reason — a board-name mismatch, a missing linker entry, a
64-bit atomic ARMv5 does not have, three absent `board.env` files, a `set -e`
misfire, a kernel driver mirrored onto two boards that have no such hardware, and
a 64-bit divide that needs a libgcc helper the kernel never links. Every one of
them was invisible while CI only ever built one board. The row below says
"Builds" because a run now says so, not because nothing has objected.
:::

## Where each board is

| Board | SoC | Status | What that means |
|---|---|---|---|
| **ea1-v1** | Intel CE5310 | **Proven** | Netboots Linux 7.1.8, reaches a shell, Wi-Fi and SSH up. Secure-boot fuse blown (rev 5): boots through `bootlinux`. Boot SPI-NOR is a writable `/dev/mtd0`; software return-to-stock and the hardware restore button are in place; the Zigbee NCP answers. |
| **ea3-v2** | Intel CE5310 | **Proven** | 7.1.8 via `bootlinux`, e1000 + eMMC + SSH, **persistent self-boot** from eMMC. Fuse blown; takes over via the CEFDK autoscript. |
| **ca1** | i.MX6SL | **Proven** | Boots our 7.1.8 kernel. openHC on eMMC ext4, Node, Rust dashboard, captive-portal Wi-Fi setup. |
| **ioxv1** | TI DM355 | **Proven** | Installs to NAND over SSH from stock or openHC, and boots from it; three failed openHC boots fall back to stock on their own. The FPGA loads itself at boot from the unit's own NAND, giving four RS-232 ports (verified both ways against a PC) and eight IR outputs (all eight verified against a GC-IRL learner at 38 kHz). Relays, contacts, the tri-colour status LED, data/link LEDs, iod and the web UI all work. |
| ea1-v2 | Intel CE5310 | Builds | Never booted; boot differences unconfirmed. Everything but its Wi-Fi comes from the EA-1 model, read off a v1. |
| ea1-v2-poe | Intel CE5310 | Builds | Never booted. `board.env` is the EA1's IO with the EA3's networking, per its defconfig — unverified. |
| ea3-v1 | Intel CE5310 | Builds | This image has never booted, but a v1 board has run the ea3-v2 image durably, with the same RAM reclaim (1.7 GB). Fuse state unknown; assume blown. It is the ea3-v2 plus the radio it kept. |
| ea5-v1, ea5-v2 | Intel CE53xx | Builds | Never booted. The audio FPGA, both DSPs, eight IR jacks (two combo), four relays and contacts are described from Control4's GPL source and stock rootfs. See [EA-5](/ea/ea5/). |
| **hc250** | TI OMAP3630 | **Proven** | Installs to the interior SD card with the flasher, from stock or openHC, and boots from it through stock U-Boot; three failed openHC boots fall back to stock, and `ohc-flash restore` (or the button) runs Control4's factory restore, IO firmware included. openHC's own LM3S1162 IO firmware; analog out/in and HDMI audio with AirPlay 2 and Spotify per output; the splash on HDMI; Zigbee on EmberZNet 6.7.8 with Control4's image put back on a return to stock; Wi-Fi as a station (no setup AP: the radio's firmware has none); settings and SSH host keys kept on the SD; updates from the web UI. Component out is configured but untried. See [HC-250 bring-up](/hc250/bring-up/). |
| **hc800** | Atom D525 | **Proven** | 7.1.8 booted, then **persistently installed** (GRUB entry on the spare kernel partition, boot-once via `savedefault`). Relays, contacts, six named IR devices, all six front LEDs, web UI, iod and sysmond. No kernel patches at all — the cheapest board here to bring up, as predicted. |


## What is genuinely finished

- **Booting an unsigned, self-built kernel** on the EA family, on the CA-1, and
  on the DM355 — three completely different bootloaders, three different
  bypasses, none of them requiring a signature.
- **Persistent installs that survive a power cycle** on the EA3, the CA-1 and
  the HC-800, with the stock image left in place as a one-button recovery. The
  HC-800's is deliberately a **boot-once**: GRUB hands the default back to
  Control4 as openHC starts, so a panic, a watchdog reset or a power cut always
  returns to a system that answers SSH. See [Working without
  serial](/shared/headless/).
- **The IO-MCU wire protocol**, end to end: bring-up out of the bootloader,
  the DLE/STX framing, IR transmit confirmed emitting 38 kHz on a live jack,
  IR capture decoding a real NEC remote, and contacts measured in both
  directions.
- **The IO-MCU bound by firmware, as a serdev device**, with no userspace attach
  and no line discipline. On the EA it is a `control4,io-mcu` child of uart1 in
  the board device tree, with its counts in each board's `.dts`. On the HC-800
  it is a `PRP0001` device under the BIOS's ttyS3 UART (`\_SB.PCI0.SBRG.UAR4`),
  from an SSDT prepended to the initrd, because that UART belongs to ACPI and a
  tree-described one would be polled too slowly for IR. Both were verified on
  hardware (an EA1 ramboot, an HC-800 kexec): the gpiochip, every lirc device
  and the MCU-routed serial ports came up, and iod took its counts from
  `/sys/class/ohc/iomcu`. See [IO as GPIO](/shared/io-as-gpio/).
- **Restarting the IO-MCU from its bootloader after a reset.** The autobaud
  knock (`55 55`) has to go before any DLE/STX frame, or the TI bootloader
  never ACKs. A reset has to be pulsed with the driver *unbound*, or the
  contact poll's next frame reaches the bootloader first and the part goes
  silent until another reset. iod's `mcu.reset` unbinds, pulses `io_reset` and
  binds again, and that was run twice on an HC-800 with IR and relays working
  afterwards each time.
- **GLES2 on the PowerVR SGX545**, which the prevailing wisdom said was
  impossible, now on a fully open stack (powervr_sgx: kernel driver, microkernel
  and Mesa driver) that runs the on-screen web view.
- **The DM355 SoC resurrection**, four files pulled back from pre-6.2 mainline
  history and forward-ported until a 7.1.8 kernel boots on ARMv5 silicon that
  upstream deleted.
- **A writable boot SPI-NOR on the EA family.** The CE5300's dedicated boot-flash
  controller (PCI `8086:08a0`, a 16 MB S25FL127S, 256-byte pages) is driven by the
  in-tree `spi-ea-ce5xx`, so the chip comes up as a writable `/dev/mtd0`. Confirmed
  on an EA1: `/proc/mtd` shows a 16 MB `mtd0` on `spi0.0`. This is what makes an
  in-place install *and* a software return-to-stock possible without serial.
- **Software return-to-stock on the EA**, openHC's own, needing no serial and no
  button. The install makes exactly one boot change — a single `script` item
  appended to the SHA-256-protected MFH item-table in SPI-NOR — so reverting is
  removing that one item, a byte-for-byte inverse the installer's code is
  unit-tested against the known-stock backup. The `mtd0` write path is **proven**:
  it rewrote the MFH on a corrupted live EA1 and read it back verified. The full
  `stock` round-trip all the way back to Control4 has **not** yet been run end to
  end on hardware. See [recovery](/shared/recovery/).
- **A hardware return-to-stock button on the EA.** Holding the front ID button
  (a `gpio-keys-polled` node in the board device tree) for ten seconds and
  letting go runs the software restore. It is fail-safe: a press already down
  when the watcher starts never counts, so a stuck button stays inert rather than
  wiping a box at boot.
- **The EA1 Zigbee NCP**, which now answers. The EHCI `has_hostpc` fix for the
  CE5300 TDI USB core lets the CP2104 bridge enumerate and the EM357 replies: a
  bare ASH reset returns `RSTACK` (0xc1) at 115200 8N1, measured on hardware.

## What is not

- **Video on the EA family beyond a 720x480 framebuffer.** CEFDK leaves a display
  pipe running and we hand that buffer to `simplefb`; nothing does a modeset.
- **Audio on the EA family.** The drivers are written and compile; four register
  fields are still inferred, so the platform driver doesn't register a PCM.
- **The BCM53125 switch under mainline DSA.** The board glue builds, but DSA has
  never attached on hardware — the second rear jack is still unusable.
- **The Zigbee NCP on the CA-1**, which answers nothing at any baud. (The EA1's
  NCP now does answer; this caveat is CA-1-specific.)
- **The full `stock` return-to-Control4 round-trip on the EA, end to end.** The
  `mtd0` write path that it rests on is proven, but the reboot into boot-init
  that reimages p1 from p2 and reverts the MFH has not yet been run through on
  hardware.
- **The return-to-stock button on the EA3.** The software path ships there too, but
  that board's GPIO line and polarity are not hardware-confirmed yet, so the
  fail-safe keeps the watcher inert until they are.
- **The HC-800 software factory-restore.** `ohc-flash factory-restore` flips the
  GRUB default to Control4's own recovery entry; it is code-complete and
  read-back-verifies, but has not been run against real HC-800 hardware.
- **Parts of the IO-MCU rework that have not run on hardware.** These are
  dropping the driver's contact cache when the part stops answering (so a
  silent part's contacts fail instead of repeating the last reading), the IO
  Extender's IO counts now coming from the lines and lirc devices its kernel
  names (the box was not on the bench), and starting the application from the
  bootloader at bind on an EA (the EA1's MCU was already running when it was
  tested; that path was proven on the HC-800).
- **The EA1 RAM reclaim.** EA1-v1 still boots on the ~176 MB CEFDK hands over,
  while ~1.8 GB sits "device reserved". The `memmap=exactmap` line that gives the
  EA3 its 1.7 GB is now written for the EA1 too — its e820 split and the fact that
  the carve-out is real, idle DRAM are *measured* on an EA1, identical to the EA3 —
  but it has not yet been booted with on an EA1, so it stays unproven until it is.

## How to read a claim on this site

Three phrases are used deliberately and mean different things:

**Measured / confirmed on hardware.** Someone read it off a live unit or watched
it happen. These are the load-bearing facts.

**Decoded / derived.** Extracted from a firmware image, a kernel binary or
published source, with the reasoning shown. Usually reliable, occasionally
wrong in a way that costs a day, the [IO-MCU profile table](/shared/io-mcu/)
has two corrections written into it for exactly this reason.

**Inferred / unverified.** A reasonable guess nobody has checked. Never act on
one of these irreversibly.

The single most expensive mistake in this project was a *confident* wrong
reading: the secure-boot fuse was measured at the wrong register offset, and
the conclusion "signature checking isn't enforced" held for weeks before an
EA3 refused to boot and proved it board-dependent. That correction is preserved
in full on the [GPL source](/shared/gpl-source/) page rather than quietly
edited away.
