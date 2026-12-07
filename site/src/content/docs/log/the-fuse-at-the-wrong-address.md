---
title: The fuse and the autoscript
topic: Secure boot
summary: CEFDK carries a full signature chain, hardware-gated by a fuse Control4 blows from some revision on. It also runs a stored autoscript before the verifying path, and bootlinux never verifies at all.
description: How CEFDK's secure boot is gated on the CE5300, and the autoscript facility that boots an unsigned kernel at every power-on.
sidebar:
  order: 5
  label: The fuse and the autoscript
---

CEFDK carries a real signature chain. `VERIFY_S2`, `VERIFY_S3(kernel bzImage)`,
`VERIFY_S3(initrd)`, each with `PASS` and `FAIL` variants, an RSA public modulus
for stage1 to stage2, and a Control4 patch that sets
`CFG_KERNEL_AUTHENTICATION=1` and swaps in Control4's own key for stage2 to
kernel.

Whether it is enforced is hardware-gated. From `brd_gen5/sec_boot_linux.c`,
after Control4's patch `0022-s3-boot-verify-fix`:

```c
if ((*(volatile uint32_t *)(dfx_mbar + 0x60) & BIT(0)) ||  /* SEC_BOOT_FUSE=1 */
    cp_strap_sts_0().strap.sec_boot)
    return true;                                            /* enforced */
```

That patch moved the fuse check from Intel's original `dfx_mbar + 0x14` to
`+0x60` bit 0, and dropped the `rev_id == 4` escape hatch the Intel version
carried. The shipping binary uses the moved location.

## The fuse is blown from some revision on

On an EA1 board revision 1, the fuse is clear and an unsigned kernel boots
through the normal path. On an EA3, the same normal-path boot fails:

```
VERIFY_S3(kernel bzImage): FAIL
```

followed by a `SOFT_HANG` and a watchdog loop, recovered fully by the
factory-restore button. The fuse is blown on that board. Where the line between
clear and blown falls by revision is not fully mapped; an EA3 revision 1 has not
been read.

Signing a kernel is not an option on a blown part. Control4 replaced Intel's RSA
key with their own, and no private key exists outside the vendor.

## bootlinux never verifies

The fuse gates exactly one thing: CEFDK's normal boot path, `hndBootKernel`.

`bootlinux` does not verify. It checks `0xAA55` and `HdrS` and jumps. And
`userInit()` runs `runAutoScript()` before the verifying normal-boot path is
reached.

CEFDK has a stored-script facility, an MFH slot type in SPI-NOR, that executes
ahead of the path that rejects an unsigned kernel. The install uses it:

```
emmc rd <gap> <ram> <size>          ; raw-read the kernel from eMMC into RAM
cache flush
ord4 <linuxKernelBase> = <ram>
bootlinux "root=/dev/mmcblk0p1 ..."  ; unverified boot
```

Stored once from the shell with `script on`, removed with `script off`. An EA3
self-boots an unsigned 7.1.8 at every power-on. No button, no host, no network,
rooted on p1 as a read-write ext4 filesystem.

## Two hardware properties the autoscript depends on

**The cache.** `emmc rd` DMAs the kernel into RAM and does not invalidate the
CPU cache, so `bootlinux` reads stale bytes and dies with `Invalid or missing
kernel` unless `cache flush` runs between the read and the jump. The shipping
shell is a reduced command set with no `msr` and no `mmc`, but `cache`, `emmc`,
`tftp`, `ip`, `ord[2|4]`, `bootlinux`, `script`, `sha`, `md5`, `ymodem`, `b53`
and `strap` are all present.

**Two eMMC addressings.** Linux's `/dev/mmcblk0` and CEFDK's `emmc` command do
not agree on the raw gap's byte offset. The container at `0x400` happens to
match; `0x800000` does not. The kernel is installed with CEFDK's own `emmc wr`
rather than Linux `dd`. Partition p1 is a real partition and `dd` is fine for
it; only the raw gap needs the bootloader's addressing.

## The install layout

Everything is reversible with the restore button, and p2 is never written:

- the signed stock kernel stays in the container as a `script off` recovery
- the openHC kernel lives in the ~25 MB raw gap between the container and p1
- the openHC ext4 rootfs is on `mmcblk0p1`
- the autoscript is an MFH item in SPI-NOR

The storage and network needed nothing special. `e1000` links, and mainline
`sdhci-pci` binds `8086:070b` by class, so the eMMC that looked like it would
need a vendor MMC patch enumerates `mmcblk0 p1 p2 p3` and mounts read-write with
stock drivers.
