---
title: Boot chain
description: How an EA board boots, from SPI-NOR through CEFDK to a kernel in a raw eMMC container.
sidebar:
  order: 4
---

All of this is read off live units over the serial console; none of it's
inference from documentation.

```
SPI-NOR ──► Intel CEFDK ──► kernel (raw eMMC) ──► initramfs /init ──► one of four boot modes
```

CEFDK announces itself on `ttyS0` at 115200 and reports the board before doing
anything else:

```
CEFDK Version : CE5300 (SMP enabled)     Boot Mode : SPI-NOR (STRAPS)
Board         : Type 1, Rev 5            MAC       : 00:0f:ff:1a:fc:a9
8051 Firmware : C0-1.0.53                Silicon   : D0 (PCI), SKU 0x08F
```

The single most important structural fact: **CEFDK lives in SPI-NOR, physically
separate from the eMMC.** Destroying the eMMC doesn't brick the unit, the
bootloader survives to reflash it, netboot a kernel, or take a new image over
YMODEM. See [recovery](/shared/recovery/).

## The boot SPI-NOR is now writable from Linux

That SPI-NOR is a 16 MB S25FL127S (256-byte pages) on the CE5300's **dedicated
boot-flash controller**: PCI `8086:08a0`, class `0501`, a separate block from the
pxa2xx SSP the BCM switch rides. The in-tree `spi-ea-ce5xx` controller driver
(a mainline-API port of Intel's out-of-tree `ce5xx_spi_flash.c`) lets the in-tree
`spi-nor` driver detect the chip by JEDEC id, so openHC gets a writable
`/dev/mtd0`. Confirmed on an EA1: `/proc/mtd` shows a 16 MB `mtd0` on `spi0.0`.
The chip is the controller's `flash@0` child in the board device tree, whose
`fixed-partitions` add read-only `cefdk` (0x0), `mfh` (0x80000) and `mfh-items`
(0x80800) as `mtd1`–`mtd3`; `mtd0` stays the whole chip, so every offset on this
page is still an `mtd0` offset.

This is the prerequisite for two things that otherwise need a serial console or an
external programmer: an **in-place install**, and a **software return-to-stock**.
openHC's install makes exactly **one** change to this flash, it appends a single
`script` item to the CEFDK Master Flash Header (MFH) item-table (at offset
`0x80000`, SHA-256 protected) that redirects CEFDK to openHC's autoscript. The
stock kernel item, the stock kernel and p2's factory payload are left untouched,
which is why returning to stock is just removing that one item. See
[recovery](/shared/recovery/) for `restore` and
[secure boot](/ea/secure-boot/) for the autoscript takeover itself.

## CEFDK cannot be interrupted on a normal boot

Tested directly: Ctrl-C, ESC, space, CR, `x` and `c4` sent continuously at
115200 through the entire CEFDK window across a reboot. No prompt, no pause.
CEFDK goes straight from its banner to `Executing Control4 Normal Boot Mode`.

The reason is narrower than "no shell". There *is* a break-in prompt; it's
gated twice:

- `userInit()` only calls it after `c4_id_button_is_pressed()` reports
  manufacturing mode. **No button, no prompt.**
- The build on these units uses `shellOnPassword` (Control4 patch
  `0035-use-password-to-enter-shell`), which reads a line, SHA-256's it and
  compares against a 32-byte digest baked into the image, beginning
  `ec 89 70 13 ad f9 …`. We do not have the preimage.

The CA-1's U-Boot uses **the identical digest**.

The way to an unlocked shell doesn't involve the password at all: see
[bootloader access](/ea/bootloader-access/).

## Boot mode selection

`/init` picks one of four paths, and every decision reads `/proc/cmdline`:

| Condition | Mode |
|---|---|
| `mfgtest` in cmdline | `/mfg_prog` |
| `recovery` in cmdline | `/recovery_boot` |
| no `/dev/mmcblk0p1` **and** no `nfsroot` in cmdline | `/dev_prog_boot` |
| otherwise | `/normal_boot` |

The stock cmdline, set by CEFDK:

```
console=ttyS0,115200 rw root=/dev/mmcblk0p1 rootwait ip=none memmap=exactmap
memmap=128K@128K memmap=1585M@1M vmalloc=586M androidboot.hardware=intelce
```

:::danger[`/dev_prog_boot` is a factory programmer, don't run it]
It mounts NFS, which is the tempting part. Its main body, read off the device:

```
format_emmc_8g            <-- wipes the entire 8 GB eMMC
create_filesystems
mount_nfs
update_factory_kernel
extract_rootfs
install_boot_kernel
install_spiflash_kernel   <-- reflashes the SPI-NOR bootloader
reboot -f
```

Running it to "try netboot" formats the eMMC and reflashes both the kernel and
the SPI-NOR from whatever the NFS server happened to be serving. The name is the
warning: *development **programmer** boot*.
:::

## The initramfs escape hatch

```
Type 'c4' followed by [ENTER] within the next 2 seconds to stop boot and
break into initramfs.
```

Typing `c4` drops to a BusyBox root shell **before** the rootfs is mounted, with
the eMMC reachable as `/dev/mmcblk0` and `dd`, `mount`, `tar` and `vi`
available. Leaving the shell continues the normal boot, so it is
non-destructive.

`exit` **panics the kernel**, it kills PID 1. Run `/normal_boot` to continue
instead.

This produces an asymmetry that governs the order of all work on these boards:

- a broken **rootfs** is recoverable over serial: the initramfs still runs;
- a broken **kernel** is **not**, because the initramfs providing the escape is
  part of the kernel image that failed to load.

Recovering from a bad kernel needs external hardware. Which is why netboot,
which touches no flash at all, is the right way to prove custom code before
anything is written.

## Where the kernel actually lives

CEFDK does **not** read the kernel from a filesystem. It reads it from a raw
offset near the start of the eMMC, and the boot log states it outright:

```
Read Kernel Size Successfully from emmc address(0x00000200)! Kernel is (7009216)(0x006af3c0) bytes
Successfully read (7009216) bytes of kernel into memory at (0x00f00000) from emmc address (0x00000400).
VERIFY_S3(kernel bzImage): PASS
```

Verified byte-for-byte on the device:

```
eMMC 0x200  u32 BE   container size          -> 00 6a f3 c0  = 7,009,216
eMMC 0x400  CEFDK container header, 0x580 bytes
              +0x10  0x8086                  Intel vendor id
              +0x14  25 05 22 20             build date, matches CEFDK's 05/25/22
              +0x28  0x00000580              offset from container start to the bzImage
eMMC 0x980  bzImage                          "HdrS" lands at 0x980+0x202 = 0xb82
```

So the recipe for a custom kernel is: build a bzImage, prepend the 0x580-byte
container header, write it at raw offset `0x400`, and write the new total size
as a **big-endian u32** at `0x200`.

`board/ea/common/post-image.sh` does the wrapping. Note that
[on a secure-boot part this path is rejected](/ea/secure-boot/) and the
kernel goes in a different place entirely.

The stock kernel isn't a file on the rootfs, searching for `bzImage` or
`vmlinuz` comes up empty. It lives in a bootloader-managed raw region, which is
another reason netboot is the sane iteration path.

## The copy window

`bootlinux` copies the protected-mode kernel to `0x100000`. Its own loader code
lives at about `0x812f07`, with the final jump near `0x8130be`. **If the copy
reaches that, it overwrites the loader mid-copy and crashes on return**, with no
diagnostic, because the code that would print one has just been replaced.

So the protected-mode kernel must stay under about **7.0 MB**
(`0x813000 − 0x100000`). Precisely: CEFDK's `bootlinux` copy window measures
**7,417,856 bytes**.

Measured on ea3-v2, x86_64, this is what one kernel carrying everything costs,
and why the board does not boot one:

| Build | bzImage | Headroom |
|---|---|---|
| features = `emmc` | 7,169,024 | 248,832 (3.4 %) |
| + unused NIC and ISO9660 trims | 7,037,952 | 379,904 (5.1 %) |
| with the `sgx` feature | ~6.47 MiB on i686 | ~1.61 MiB |

`.text` is 9.6 MB and `.rodata` 3.4 MB. The configuration is already lean, no
netfilter, IPv6, Bluetooth, SCSI/ATA/MD, DRM, sound, media, ftrace or debug info.
**A 64-bit kernel on this board simply costs about 7 MB.**

### What that forces

The window bounds the kernel CEFDK starts, not the kernel the board ends up
running. CEFDK's autoscript reads a fixed number of bytes, a slot size frozen at
install time, so it can only start a kernel that fits. What it starts is a lean
**bootstrap** kernel carrying just enough to reach p1: e1000, sdhci/mmc, ext4,
serial, PCI and ACPI.

`S00kexec` then runs before any service and kexecs `/boot/bzImage` from p1.
kexec has no size limit, so the **real** kernel is as large as it needs to be,
and builds in DRM, the SGX545 driver with its microkernel linked in through
`EXTRA_FIRMWARE`, the CE5300 KMS driver and the regulator core. None of those
would fit under 7.0 MB. The ASoC audio stack still loads as modules from p1.

The handoff cannot wedge the board. It needs both `/boot/ohc-kexec.enable` and
the staged kernel present, and the kernel it starts carries `ohc_kexec=1`, which
makes the script exit on the second pass rather than kexec again. Delete either
file and the board boots the bootstrap kernel as usual, which is the recovery
path.

It passes `intel_iommu=off` unconditionally. The real kernel builds Intel VT-d
in, because DRM pulls `IOMMU_SUPPORT` and `INTEL_IOMMU` then defaults on, and
this SoC's VT-d breaks SDHCI ADMA DMA, so the eMMC never initialises and root
never mounts. The bootstrap kernel has no IOMMU driver, so the option is a no-op
there.

One detail worth having: `/dev/fb0`'s scanout buffer survives kexec, so the
splash drawn on the bootstrap kernel stays on the panel straight through the
handoff, instead of leaving the screen blank for the several seconds the real
kernel spends bringing up the eMMC.

## Three board quirks you will hit

**The UART clock is 8× standard.** The CE5310's `0x3f8` UART runs at 14.7456
MHz, but the kernel's legacy COM table assumes 1.8432 MHz, so on that table
`console=ttyS0,115200` drives the wire at `8 × 115200 = 921600`. openHC's
kernels keep the legacy slots empty (`reserve=0x3f8,8,0x2f8,8`), so `ttyS0` is
the UART's PCI port, which `8250_pci` registers at the real clock, so
`console=ttyS0,115200n8` is right. Before that, `earlycon=uart8250,io,0x3f8,115200n8,14745600`
writes to the same UART at its legacy I/O address. An install whose CEFDK
autoscript still passes `console=uart8250,io,0x3f8` (flashers before 2026-12)
matches the empty legacy slot that becomes `ttyS0`, so it still works;
reinstalling with the current flasher cleans the line up.

**PCI BARs come up unassigned.** CEFDK only programs the BARs for what it uses,
so the kernel finds `ath9k` and `e1000` with BAR 0 = `0x00000000` and cannot
`ioremap` them. Boot with **`pci=realloc,nocrs`**, baked into `CONFIG_CMDLINE`
(x86 prepends it to the loader's line).

There's a related trap on the 8250 driver. The four legacy ISA declarations
consume every 8250 slot, so the **real PCI UARTs** can't register at all:

```
Couldn't register serial port 0, irq 25 ... -28    (ENOSPC)
```

This is why every hunt for the Zigbee radio on `ttyS1..3` came back empty,
those are the legacy ports, they enumerate with `irq = 0`, and a port with no
IRQ transmits fine but never receives. That was once worked around by raising
`SERIAL_8250_NR_UARTS` to 8. Now only two legacy slots exist
(`RUNTIME_UARTS=2`), `reserve=0x3f8,8,0x2f8,8` keeps the legacy probe out of
them, and `8250_pci` registers the PCI UARTs into them with their IRQ.

**A kexec out of a kernel whose GPU driver has probed breaks the next kernel** (measured with the DDK's `pvrsrvkm`). Once it has bound the SGX545
(01:02.0), the core stays live after the driver lets go: its shutdown hook, and
even a full unbind, leave it out of reset. The kernel kexec'd next then gets
reads from the HPET and IOAPIC that return the *previous* read's value, so the
HPET looks frozen (`clocksource: Watchdog hpet interval: 0ns`) and interrupt
routing breaks. DMA dies with it: SDHCI `Timeout waiting for hardware interrupt`,
e1000 `Detected Tx Unit Hang`, EHCI `-110`. Which kernel comes next does not
matter. The bootstrap → real-kernel handoff is unaffected, because the bootstrap
never binds the GPU.

How much can be saved depends on whether the GPU ever rendered:

- **GPU bound but never used** (display off since a *cold* boot): holding the SGX in soft
  reset (`EUR_CR_SOFT_RESET` = all units) after its driver shuts down gives a
  healthy next kernel. The real kernel does this itself at kexec and reboot
  (`board/ea/common/kernel/drivers/gpu/ce5300-sgx-quiesce.c`). On an older kernel,
  first run `echo 0000:01:02.0 > /sys/bus/pci/devices/0000:01:02.0/driver/unbind; devmem 0xdc000080 32 0x3f`.
- **GPU used** (the panel web view ran): nothing found so far saves the next
  kernel. Unbind plus soft reset, and even every safe SGX register put back to
  its power-on value (events cleared, MMU back to bypass, clock gating off), still
  leave it with dead DMA and garbled bus-1 reads.

A warm reboot does not clear the used state: CEFDK's reset leaves the SGX as it
was, so after a GPU-used boot only a power-cycle gets back to "never used". That
is harmless on the normal boot path. The bootstrap never binds the GPU, so its
S00kexec handoff to the real kernel works after a warm reboot too. That is also
the handoff `restore stock` uses: S00kexec boots the real kernel with p1's
boot-init as its RAM disk, and boot-init kexecs nothing.

So nothing in the product kexecs out of the real kernel. `restore stock`
reboots and restores from that early handoff, and `restore recovery-kexec` refuses
while the GPU driver is bound. To RAM-test an image on an installed box, set
`OHC_DISPLAY_ENABLE=0`, **power-cycle** (a `reboot` is not enough), then unbind +
reset as above and kexec.

Don't poke other SGX registers by hand: on an uninitialised core, reading e.g.
`EUR_CR_USE_CODE_BASE_0` (0xa0c) hangs the bus.

## Recovery nets, all proven on hardware

| Net | Trigger | Result |
|---|---|---|
| Recovery kernel | recovery button at power-on | factory kernel from eMMC + p2, full reimage |
| initramfs shell | type `c4` in the 2 s window | BusyBox before rootfs mounts |
| Watchdog | any hang or panic | CEFDK's 300 s watchdog reboots the box |

A confused CEFDK state after `bootkernel -b` experiments is cleared by a plain
power-cycle with no button held.
