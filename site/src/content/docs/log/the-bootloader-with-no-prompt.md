---
title: The bootloader with no prompt
topic: Bootloader
summary: CEFDK has a break-in shell, gated behind a manufacturing-mode button and then a password check. The usable serial escape is in the kernel initramfs instead, and it decides what is recoverable.
description: How CEFDK gates its break-in shell on the CE5300, the initramfs escape that exists instead, and the four boot modes in /init.
sidebar:
  order: 2
  label: The bootloader with no prompt
---

CEFDK is Intel's own bootloader for the CE series. It announces itself on
`ttyS0` at 115200 and states what it is before doing anything else:

```
CEFDK Version : CE5300 (SMP enabled)     Boot Mode : SPI-NOR (STRAPS)
Board         : Type 1, Rev 5            MAC       : 00:0f:ff:1a:fc:a9
8051 Firmware : C0-1.0.53                Silicon   : D0 (PCI), SKU 0x08F
```

Four facts in six lines. The boot source is strap-selected. An 8051 runs its own
firmware alongside the Atom. The silicon stepping and SKU are printed. The MAC is
held by the bootloader, not the kernel.

Then it prints `Executing Control4 Normal Boot Mode` and it is gone. No pause,
no countdown, no "press any key".

It does have a break-in shell. `brd_gen5/user_init.c` in the GPL drop carries
one. It is gated twice: `userInit()` offers it only once
`c4_id_button_is_pressed()` reports manufacturing mode, so a normal boot never
presents it, and the build on these units is `shellOnPassword`, which takes a
password rather than the literal `c4` older builds used. The hash is not in the
drop.

## The usable serial escape is in the kernel

A serial break-in does exist on these units, inside the kernel's initramfs:

```
Type 'c4' followed by [ENTER] within the next 2 seconds to stop boot and
break into initramfs.
```

Two seconds, no password, into a BusyBox root shell before the rootfs is
mounted. The eMMC is reachable as `/dev/mmcblk0`, with `dd`, `mount`, `tar` and
`vi` present. Leaving the shell continues the boot.

`exit` does not leave it. The shell is PID 1, so `exit` panics the kernel.
`/normal_boot` is the way out.

Where that shell lives sets what can be recovered over serial alone:

- a broken **rootfs** is recoverable, because the initramfs still runs
- a broken **kernel** is not, because the initramfs that provides the escape is
  part of the kernel image that failed to load

Recovering from a bad kernel needs a clip onto the flash. So nothing is written
to flash until it has already booted from RAM.

## /init has four boot modes

`/init` reads `/proc/cmdline` and picks one of four paths:

| Condition | Mode |
|---|---|
| `mfgtest` in cmdline | `/mfg_prog` |
| `recovery` in cmdline | `/recovery_boot` |
| no `/dev/mmcblk0p1` **and** no `nfsroot` | `/dev_prog_boot` |
| otherwise | `/normal_boot` |

The third row carries weight. `/dev_prog_boot` mounts NFS, which reads like a
netboot path. Its body, off the device:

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

It is a factory programmer. It formats the eMMC and reflashes both the kernel
and the SPI-NOR bootloader from whatever an NFS server happens to be serving. A
board that has lost `/dev/mmcblk0p1` and carries no `nfsroot` on its cmdline
falls into it on its own.

## What the stock kernel will mount

A plain NFS root runs on a stock EA1 with no bootloader access at all, served
from a laptop by a userspace NFSv3 server, so no root, no `/etc/exports`, no
privileged ports:

```
$ chroot /tmp/nfstest /bin/busybox sh -c '...'
  chrooted OK
  marker : netboot-root-marker-1785539875
  uname  : 3.12.74
  bin/   : busybox cat echo hostname ls mount ps sh sleep uname
```

Binaries execute using the NFS-served dynamic loader and libc. The stock kernel
mounts and runs a complete network-served root with zero writes to the device.
