---
title: Three more boot chains
topic: Recon
summary: A U-Boot that looks for a file that was never shipped, a PC running GRUB 0.97, and a 2009 DaVinci with a netboot command left armed from the factory.
description: The CA-1, HC-800 and IO Extender boot chains, and what each vendor configuration actually contains.
sidebar:
  order: 7
  label: Three more boot chains
---

Three boards, three unrelated bootloaders, and in each case the stock
configuration already describes the whole boot path in readable form.

## The CA-1 looks for a file that is not there

The CA-1 runs stock U-Boot 2014.04 out of SPI-NOR. Its `bootcmd`, read off the
environment:

```
if mmc rescan; then
  if run loadbootscript; then run bootscript;      # 1. boot.scr on p1
  else if run loadimage; then run mmcboot;         # 2. zImage on p1
       else run loadtftp; fi;                      # 3. TFTP
  fi;
else run netboot; fi
```

`loadbootscript` is `fatload mmc 1:1 ${loadaddr} boot.scr` and `bootscript` is
`source`. No `boot.scr` ships on the unit. The bootloader checks for one first,
every boot, and finds nothing.

The U-Boot console itself is password-gated, so the environment is read and
written from Linux instead. `fw_printenv` and `fw_setenv` are both in the
vendor rootfs with a valid config.

### High Assurance Boot is Open, on three independent grounds

**The fuse.** `HW_OCOTP_CFG5` reads `0x00000000`. `SEC_CONFIG[1]` is the bit,
and `0` is Open.

**U-Boot is built for signing and was never signed.** The IVT at flash offset
`0x400` parses cleanly and its CSF pointer is populated, pointing at a slot
holding 8 KB of zeros. No `0xD4` tag, no certificate. The binary carries the
HAB machinery, `hab_status`, `hab_auth_img` and the string
`"Secure boot enabled"`, so it was compiled with `CONFIG_SECURE_BOOT` and
reserves the space. The signing step never ran. A Closed part would parse that
zero-filled slot and refuse to boot.

**The ROM would not cover the kernel anyway.** HAB authenticates only what the
boot ROM loads. `bootcmd` never calls `hab_auth_img`, and the kernel is a plain
`bootz` from a FAT partition. No dm-verity, no signed rootfs, no measured boot.

Reading that fuse has a catch worth recording. The vendor `fsl_otp` driver
returns `0xbadabada` for one fuse and then reads empty for every fuse after it,
staying wedged until reboot. Cross-checking against the OCOTP shadow registers
is not possible on the stock rootfs either: `read()` on device memory returns
`EFAULT` on ARM, it needs `mmap`, and the image has no interpreter and no
`devmem` applet.

### The device tree describes a different board

Control4 started from `imx6sl-evk.dts` and never changed the `compatible`,
which still reads `"fsl,imx6sl-evk"`. Several devices in the vendor DT are not
on this board at all: an Elan touchscreen, an accelerometer, an E-ink PMIC.

Two more are actively wrong. `usdhc1` and `usdhc2` carry `cd-gpios` and
`wp-gpios`, and there is no card slot and no write-protect switch on either;
both are soldered parts. And the `bus-width` properties are inverted relative
to the pinmux. The DT says usdhc1 is 8-bit and usdhc2 is 4-bit. The pin groups
say usdhc1 has 6 pins and usdhc2 has 10. The pins are ground truth: usdhc1 is
the 4-bit SDIO radio, usdhc2 is the 8-bit eMMC.

### What the factory button reaches

`check_factoryrestore()` reads the recessed button's pin before `bootcmd`
runs, and boots a recovery kernel from SPI-NOR. That path is entirely
pre-`bootcmd` and is not password-gated.

The recovery kernel's initramfs offers a two-second `c4` and ENTER break-in to
a root shell. A full factory restore reimages the rootfs and rewrites the stock
kernel, and it leaves extra files on p1 in place.

## The HC-800 is a PC

Its boot chain is AMI BIOS, then GRUB 0.97, then a bare bzImage named in
`/boot/grub/menu.lst` on an ext3 partition. Nothing in that chain verifies
anything: no secure boot, no signed kernel, no container format, no measured
boot.

The vendor layout has one detail that explains itself. GRUB 0.97 cannot read
ext4 extents, so the kernel cannot live on the ext4 root. Control4 gave the
kernel its own small ext3 partition, `sda3`, with 165 MB free, which GRUB can
read every byte of.

`timeout 0` with `hiddenmenu` means no interactive menu is ever drawn. The
installed `stage2` does carry the `initrd FILE` builtin and the
`[Linux-initrd @ 0x%x, 0x%x bytes]` loader message, so initrd works.

This board needs no kernel patches at all. Every driver has been mainline for a
decade. One default bites: `CONFIG_SERIAL_8250_RUNTIME_UARTS` is 4 and this
board has five UARTs, so `ttyS4`, the Zigbee radio, never appears unless both
`NR_UARTS` and `RUNTIME_UARTS` are set to 5.

## The IO Extender has a netboot command left armed

The oldest board in the set, a 2009-era DM355 running a 2.6.28 kernel, has the
friendliest boot environment of any of them. Its stock U-Boot environment
already contains `tst`, which does DHCP, TFTPs a kernel and boots it from RAM.
Two flash banks plus a recovery image, and every MTD tool already on the box.

It has one sharp edge. `run tst` does not fall through on a *silent* TFTP
failure. If DHCP succeeds but TFTP never answers, U-Boot loops forever, because
it ignores ICMP port-unreachable. A fall-through of `run tst; run oldbootcmd`
only fires on failures U-Boot recognises, so recovery needs either no DHCP at
all, which aborts `tst`, or a definitive TFTP error reply.

`tst` carries a hardcoded TFTP server address of `192.168.0.10`. Aliasing that
address onto an ordinary LAN interface is enough to serve it, with no
point-to-point adapter and no U-Boot prompt, as long as the board is handed an
address on the same subnet so its hardcoded server needs no gateway hop.

## The shape of all three

Three bootloaders with nothing in common, and the same property each time. The
vendor's own boot path has an unused branch: a file that is never present, a
menu entry that can be appended to, an environment command left armed from the
factory. In each case the stock configuration is readable from the running
system, and says exactly what the next power-on will do.
