---
title: Installing on a controller
description: The per-board install path, over SSH, over a serial console, or by copying three files.
sidebar:
  order: 2
---

Four boards, four install paths, because each one takes a different route into its
bootloader. **Read [recovery](/shared/recovery/) first.**

The [flasher](/build/flasher/) automates the EA and CA-1 paths and will
identify the board for you. This page is what it does, and what to do by hand.

## Which method applies

| Method | What it does | Boards | Needs |
|---|---|---|---|
| **network** | over SSH into a running system: writes the eMMC container and, on a secure-boot part, the boot autoscript | EA family | an IP address |
| **uboot** | over SSH from stock or openHC: boots a RAM installer once through U-Boot's `${script}`, writes the root to p2 from it, leaves `boot.scr` on the vfat partition | CA-1 | an IP address |
| **serial** | drives the CEFDK shell over a console | EA family | a USB-serial adapter and the ID button |
| manual | copy two files, edit a text file | HC-800 | an IP address |

The serial method is the **fallback**, not the default. It exists for the case
where nothing is running to SSH into.

## EA family

### Non-destructive first: netboot

Nothing here writes flash, and a power cycle returns the unit to stock.

```sh
make image BOARD=ea3-v2
make netboot BOARD=ea3-v2
```

`make netboot` serves BOOTP and TFTP, waits for the CEFDK shell to appear, then
drives the whole `bootlinux` sequence over the serial console itself and streams
the boot log to `output/boot-console.log`.

The **only** thing it can't do is hold the **ID button** for you, so it prints a
reminder and waits (default 300 s). It needs `sudo` because BOOTP and TFTP are
privileged ports, and a USB-serial adapter on the console header.

To get a bootloader shell instead of booting a kernel: `make probe`, then the same
ID-button power-cycle.

Full protocol detail: [bootloader access](/ea/bootloader-access/).

### Persistent, over the network

The two-stage install writes the kernel and initramfs, reboots the unit into RAM,
then writes the rootfs to p1 and reboots into that. The destructive step happens
while running **from RAM**, not from the filesystem being replaced.

```sh
ohc-flash identify <host>
ohc-flash plan ea3-v2                     # what it would do, without doing it
ohc-flash install <host> --images output/images --yes
```

What it establishes, all reversible via the restore button, with **p2 never
written**:

- the signed stock kernel stays in the container as a `script off` recovery;
- our kernel goes in the ~25 MB raw gap between the container and p1;
- our ext4 rootfs goes on `mmcblk0p1`;
- on a secure-boot part, the autoscript goes in SPI-NOR as an MFH item.

The fuse is blown on every EA measured so far (the ea3-v2 and an ea1-v1 rev 5),
so the autoscript is required: see [secure boot](/ea/secure-boot/).

The same command re-installs over a box that already runs openHC. It is not an
in-place upgrade: **stage 2 re-images p1**, so everything on it (`/opt`, `/root`,
`/etc` config, ssh keys) is lost unless you back it up first. The CLI warns and
asks before stage 1 when it finds openHC on p1.

- **The MFH item is reused.** openHC's existing MFH item is rewritten in place
  rather than a second one appended. The table has no room for a second item on
  an ea1-v1.
- **Nothing is written until the checks pass.** Every check, the MFH edit
  included, runs before the first eMMC write, so a refusal leaves the box as it
  was.
- **The old p1 is held back for stage 2.** Stage 1 leaves a one-shot
  `/.ohc-reinstall-pending` on p1. On the next boot, boot-init comes up on the
  network for stage 2 instead of pivoting into the old rootfs. If stage 2 never
  runs, the following reboot boots the old p1 as before.

:::caution[Install to the raw gap with CEFDK's `emmc wr`, not Linux `dd`]
Linux `/dev/mmcblk0` and CEFDK's `emmc` command don't agree on the raw gap's byte
offset. The container at `0x400` coincidentally matches; `0x800000` doesn't.
Partition p1 is a real partition, so `dd` is fine for it: only the raw gap needs
the bootloader's own addressing.
:::

### Going back

`ohc-flash restore`, the web UI's **Reset to stock** or `restore stock` on the
box returns it to Control4 with no button: Control4's kernel back in its slot,
openHC's autoscript off, p1 reimaged from p2, and the radio and IO firmware
back. See [recovery](/shared/recovery/#openhcs-own-software-return-to-stock).

The recessed factory-restore button is the fallback. It reimages kernel, rootfs
**and** CEFDK from p2, but it leaves openHC's autoscript. On the next boot
boot-init sees Control4 on p1 and turns the autoscript off itself, then reboots
into stock (see [recovery](/shared/recovery/#what-the-factory-restore-button-actually-does)). Or, if the box still boots, `script off` at the CEFDK
shell restores the stock verified boot path without touching anything else.

## CA-1

The stock `bootcmd` sources `${script}` (`boot.scr`) from the eMMC's **vfat p1**
before it falls back to the stock kernel, so openHC boots from three files there:
its zImage, its DTB and a `boot.scr` that mounts the root on **p2**. p2 is also the
root of whatever runs now, and a mounted root cannot be overwritten, so the
flasher installs in two stages, like the EA's:

```sh
ohc-flash install <ip>                    # stock or openHC; downloads the release
ohc-flash install <ip> --images openhc-ca1-v0.1.0.zip
```

1. **From the running system** it copies a RAM installer to p1 under names of
   its own (`ohc-install-zImage`, `ohc-install.dtb`, `ohc-install-initrd`,
   `ohc-install.scr`), sets U-Boot's `script` to `ohc-install.scr` with
   `fw_setenv`, and reboots. The installer's initramfs is built by the flasher
   from the release's own `rootfs.tar` (busybox, musl and dropbear, nothing
   else), and comes up on the address the box had, with the same SSH keys.
2. That script sets `script` back to `boot.scr` and saves the environment
   **before** it boots the installer. Every later boot is the one the box had: an
   installer that never comes up costs a power cycle, a `bootz` that fails runs
   `bootcmd` again, a kernel panic reboots (`panic=10`), and an installer no
   flasher reaches within ten minutes reboots itself.
3. **From the installer** p2 is a plain block device: the flasher streams
   `rootfs.ext2` to it, copies the per-box settings in `/data/ohc/*.env` (radio
   mode, for one) and root's `authorized_keys` into the new root, puts the release's zImage, DTB and
   `boot.scr` on p1, removes the installer and reboots into openHC.

Everything else on p2 is gone afterwards, `/data` included: back up what you
want to keep. Control4's recovery is untouched: p3 and the SPI-NOR recovery kernel
are never written, so `ohc-flash restore` (or the recessed button) still puts
stock back.

By hand, from `make image BOARD=ca1`: the same three files onto p1, and
`rootfs.ext4` onto p2 from something that is not running on p2 (the stock
recovery kernel's `c4` shell, or `make netboot BOARD=ca1` with the ID button held
at power-on for manufacturing mode, which writes no flash at all).

:::danger[The U-Boot console is password-locked]
There is no way to a U-Boot prompt over serial on this board, the autoboot
break-in is SHA-256 gated. If a bad `boot.scr` hangs the box, recovery is the
**factory-restore button plus the recovery kernel's `c4` shell**, and a full
factory restore alone will *not* fix it because it doesn't delete extra files.
See [CA-1 recovery](/ca1/#recovery-when-a-bad-bootscr-hangs-the-box).
:::

## HC-800

Everything goes over SSH from stock Control4 or a running openHC. Nothing needs
a serial console or the ID button, and the factory-restore partition (`sda2`) is
never written. All four flows below were run on a unit on 2026-10-02.

### Install (the default)

```sh
ohc-flash install <host> --images openhc-hc800-<version>.zip      # --method grub, persistent
ohc-flash boot    <host>      # reboot into it
```

This copies the images onto `sda3` (the ext3 kernel partition, ~165 MB free)
and appends a third GRUB entry as the GRUB `default`, so every boot, power cuts
included, runs openHC. That is the flasher's default on every board. Both
vendor entries and the `factorydefault` lines stay byte-identical, and GRUB 0.97
loads the full 43 MB image from there.

If a kernel won't load, `fallback 1` boots stock. A kernel that loads and then
panics reboots into itself; holding the ID button at power-on gets you out of
that. The button runs Control4's factory restore, which wipes our files from
`sda3`, so the next boot falls back to stock.

`--boot-once` is the cautious variant for a box you can't reach. It sets
`default saved`, and openHC's entry runs `savedefault 1` before it boots, so
every openHC boot hands the default straight back to Control4. A panic, power
cut or reset then always lands on stock, which answers SSH, and
`ohc-flash boot` re-enters openHC by changing one byte. Re-running `install`
rebuilds the entry, so it switches between the two modes.

### Try it from RAM (writes nothing)

```sh
ohc-flash install <host> --images openhc-hc800-<version>.zip --method kexec
```

The tool mounts a tmpfs sized to the release at `/mnt/ohc-stage`, copies the
kernel and initramfs into it, and `kexec`s into openHC from whatever is running.
The stock image ships no `kexec`, so the hc800 bundle carries a static i686 one
(`kexec-i686-static`) that the tool pushes when the box has none. A power cycle
returns the box to stock. The release is about 43 MB (13.8 MB kernel + 29.7 MB
initramfs), which no longer fits in the stock image's 32 MB `/tmp`. That's why
the tool stages in its own tmpfs.

### Undo

```sh
ohc-flash uninstall <host>   # put back the as-shipped menu.lst, delete our files from sda3
ohc-flash restore   <host>   # Control4's own factory restore, once, then stock
```

`restore` is the software ID button. It appends two one-shot entries and points
the saved default at the first:

1. A copy of the factory entry. The box runs Control4's restore once (about 5
   minutes, re-imaging `sda3`/`sda4` from `sda2`), and its `savedefault` points
   at the next entry.
2. Stock's first boot: a copy of the stock entry whose kernel line adds an
   `rdinit=/bin/sh -- -c "…"`. That shell runs inside Control4's kernel-embedded
   initramfs, creates `/tmp` (mode 1777) on `sda4`, and then hands over to
   Control4's own `/init`. (`init=` would not do: that `/init` reads it into a
   variable it never uses. The script ends in ` #` because stock's 3.16 kernel
   strips a quoted argument's opening quote but leaves the closing one, and the
   `#` makes it a comment.) Control4's restore never creates `/tmp`, and
   without it Director restarts every 20 seconds. Its `savedefault` points back
   at the stock entry, so every later boot is plain stock.

Nothing logs in to the box after the restore. It never writes `default 0`:
Control4's `restore.sh` reboots without touching `menu.lst`, so that restores
forever. An earlier version of the tool did exactly that. The web UI's
*Reset to stock* writes the same entries. The ID button does not: it boots
Control4's own entry 0, so after a button restore `/tmp` is missing until
openHC is installed again or `uninstall` runs.

`uninstall` also checks that stock's root (`sda4`) still has its `/tmp` mount
point, mode 1777, and creates it if not. Stock mounts a tmpfs there, and without
the directory Control4's Director restarts every 20 seconds. Control4's own
factory restore never creates it: the root tarball on `sda2` has no `tmp`, and
neither `restore.sh` nor stock's `rcS` makes one.

The first `menu.lst.pre-openhc` the tool writes is the as-shipped file, and it
is never overwritten. Keep a byte copy of `sda1` off the box too. It is the one
partition with no on-disk recovery.

:::caution[Plain `scp` doesn't work against these units]
Modern OpenSSH `scp` speaks SFTP and the vendor's dropbear has no `sftp-server`,
so it dies with `subsystem request failed on channel 0`. Pipe through `ssh` as
above, or use `scp -O` to force the legacy protocol. Both verified byte-for-byte.

The dropbear also races its pty handshake under `sshpass` about one connection in
three and fails with "Permission denied". Just retry, or open one `ControlMaster`
session and reuse it.
:::

A serial console on `ttyS0` at 115200 sees GRUB itself if it doesn't come back.

## IO Extender V1

### Install to NAND

`ohc-flash` installs openHC over SSH, with no serial console and no button,
from either stock Control4 or a running openHC (method `nand`):

```sh
ohc-flash install <host> --images openhc-ioxv1-<version>.zip   # ~2-3 minutes
```

The image goes in a 32 MiB slot at `0x10000000`, the start of the half of the
512 MiB NAND that stock never partitioned. No stock partition, bootloader or
recovery image is touched. The tool uploads, checks the md5, erases, writes,
reads the slot back through ECC, and only then changes U-Boot's environment:
`bootcmd=run ohcboot`, plus a boot-attempt counter, `ohc_try`.

Each boot, U-Boot bumps `ohc_try` and saves it before starting openHC, and openHC
clears it once its uplink has carrier and an address. A kernel that panics,
hangs (U-Boot arms the hardware watchdog and openHC feeds it) or never gets a
network leaves the count climbing, and at 3 U-Boot runs the untouched stock boot
instead. That was tested by installing a kernel command line that panics: three
counted attempts, then stock Control4, with nobody touching the box. From stock,
`install` again takes it back.

```sh
ohc-flash boot      <host>   # boot openHC again, e.g. after a fallback
ohc-flash uninstall <host>   # make U-Boot boot stock Control4 again
ohc-flash restore   <host>   # factory: U-Boot's default bootcmd, our variables gone, slot erased
```

### Netboot (development)

The stock U-Boot's `run tst` DHCPs, TFTPs a kernel and boots it from RAM without
touching flash. An install replaces the `bootcmd` that runs it, so to netboot an
installed box, set `bootcmd` back to `run tst; run oldbootcmd` with `fw_setenv`.

The board's `tst` TFTPs `hammer/uImage` from a hardcoded `192.168.0.10`, so the
serving machine has to hold that address. `ohc-flash netboot` answers DHCP for
that one MAC and serves the image; on macOS it runs without `sudo`:

```sh
sudo ifconfig en0 alias 192.168.0.10 255.255.255.0   # once per boot of the Mac
ohc-flash netboot --board ioxv1 --mac 00:0f:ff:xx:xx:xx \
    --image openhc-ioxv1-kernel.img --minutes 600
# power-cycle the IO Extender; it comes up at 192.168.0.50
```

Nothing proprietary has to be supplied: at boot, `S12fpga` copies the FPGA
bitstream read-only from the unit's own recovery rootfs on NAND.

If the LAN router already holds a lease for the box's MAC it usually answers
first, and the board then TFTPs through the gateway and never reaches you.
Delete or block that lease on the router.

To boot it over the main LAN with no point-to-point adapter and no U-Boot prompt,
see [the LAN TFTP-answer trick](/iox/#booting-it-with-no-serial-console-at-all).

## Before the first boot on any board that has never booted

**Attach a serial console.** Every one of the four proven boards produced at least
one failure that only appears on silicon: a cache that needed flushing, an
interrupt domain that was never created, a file-operation flag that only matters
on `open()`, a pin muxed to a peripheral that isn't on the board.

None of those were visible from a build.
