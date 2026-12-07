---
title: Answering with a cookie
topic: Bootloader
summary: CEFDK's manufacturing mode BOOTPs for a kernel and drops to an unlocked shell whenever the fetch fails. bootlinux loads a bzImage from a RAM global with no signature check.
description: The C4_COOKIE manufacturing-mode protocol, the unlocked CEFDK shell its error path reaches, and the bootlinux loader.
sidebar:
  order: 3
  label: Answering with a cookie
---

CEFDK's manufacturing mode brings up Ethernet and BOOTPs for a kernel. The reply
it accepts is fully specified in the GPL source. The cookie is `C4_COOKIE`, in
DHCP option 60: `const char* C4_MFG_COOKIE = "C4_COOKIE";` from
`0007-control4-bootflow.patch`.

A reply CEFDK accepts needs the RFC1048 magic cookie, option 60 set to that
string with its trailing NUL, because it copies a fixed ten bytes and `strcmp`s,
a `siaddr` naming a TFTP server, and a `file`.

## Manufacturing mode is one of two buttons

CEFDK reads two GPIOs at power-on:

```c
#define C4_BUTTON_RECOVERY 31   // the recessed factory-restore button
#define C4_BUTTON_ID       32   // the ID button on the back
```

The recovery button boots the recovery kernel from eMMC and does a factory
restore. The ID button enters manufacturing mode and netboots. The banner names
whichever is held: `Factory Restore (Button): Enabled` or
`Manufacturing Mode: Enabled`.

## The error path reaches the unlocked shell

Every failure after the cookie matches calls `shell(0, NULL)`, the unlocked
shell, rather than the SHA-256-gated `shellOnPassword()`:

```c
if (tftpDownload(...) == 0) {
    if (hndBootKernel(4, mfgArgs) != CMD_HANDLED)
        shell(0, NULL);      // boot/verify failed -> shell
} else
    shell(0, NULL);          // tftp failed -> shell
}
```

Answer with the cookie, then let the automatic TFTP fetch fail. CEFDK prints
`Failed to tftp manufacturing Kernel. Dropping to shell.` and hands over
`shell>` with no password. Naming a bootfile that is not served satisfies the
protocol far enough to be trusted, then fails into the prompt. The real kernel
is served to the manual `tftp get` typed at the shell.

## The BOOTP has tight link timing

On a direct cable between controller and host this fails in a way that looks
like a rejected cookie. CEFDK prints `Bootp configuration failed`, falls back to
a normal boot, and nothing reaches the server.

It is gigabit autonegotiation. When the controller powers on, both ends
renegotiate, and a USB-Ethernet adapter can take longer to start forwarding than
CEFDK's entire twelve-retry BOOTP window. A switch between the two holds the
host link up permanently, so it forwards CEFDK's BOOTP the instant the
controller negotiates. A warm reboot, holding ID and running `reboot` from a
serial login, resets the SoC without dropping the PHY, so the link never goes
down at all.

The reply goes to the subnet-directed broadcast, `192.168.1.255`, rather than
the limited `255.255.255.255`, or a multi-homed host sends it out the wrong
interface. CEFDK also asks for a 47040-byte TFTP block, larger than one
datagram, so `blksize` is capped at 1468.

## Two boot commands, one of them unverified

| Command | Verifies | Notes |
|---|---|---|
| `bootkernel` | **yes**, `isAuthNeeded()` to RSA `verifyStage3Common` | `SOFT_HANG`s on failure |
| `bootlinux "<cmdline>"` | **no**, `0xAA55` and `HdrS` only | loads from a global at `0x000c90a4` |

`bootlinux`'s handler is a plain Linux bzImage loader. It checks the boot magic
at `+0x1fe` and `"HdrS"` at `+0x202`, copies the setup to `0x40000`, the
protected-mode kernel to `0x100000`, the cmdline to `0x48000`, and far-jumps to
the 16-bit entry. There is no RSA, no hash and no fuse read in it.

The load address is a runtime global, `linuxKernelBase`, at `0x000c90a4`. CEFDK's
image is linked at `0x7d0000` but its writable data relocates down to around
`0xc9000` at runtime. `0x7d90a4` is a same-valued lookalike in a boot-descriptor
table; a write there has no effect.

An optional ramdisk comes from three more globals: `0x837560` for the present
flag, `0x837564` for the address, page-aligned meaning use-in-place, and
`0x837568` for the size.

## The netboot sequence

```
tftp get <server> 0x06000000 bzImage          # kernel into scratch RAM
tftp get <server> 0x04000000 rootfs.cpio.gz   # initrd, page-aligned
ord4 0x000c90a4 = 0x06000000                  # linuxKernelBase -> kernel
ord4 0x00837560 = 1                           # ramdisk present
ord4 0x00837564 = 0x04000000                  # ramdisk addr, in place
ord4 0x00837568 = <initrd size>               # ramdisk size
bootlinux "console=ttyS0,115200 pci=realloc,nocrs ..."
```

All of it is RAM-only. A power cycle returns the unit to stock Control4. The one
step no software performs is holding the ID button.
