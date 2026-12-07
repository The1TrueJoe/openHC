---
title: Seven megabytes
topic: Kernel
summary: CEFDK stages your kernel 7 MB below its own loader and copies with no bounds check. Its UART also runs at eight times standard, and it leaves most PCI BARs unprogrammed.
description: The CEFDK copy window, the 8x legacy UART clock, and unassigned PCI BARs on the CE5300.
sidebar:
  order: 4
  label: Seven megabytes
---

Three properties of CEFDK govern every kernel that runs on an EA board. None of
them is documented, none produces an error message, and all three are visible
only by reading where the firmware put itself.

## The copy window

`bootlinux` copies the protected-mode kernel to `0x100000`. CEFDK's own loader
code lives at about `0x812f07`, with the final jump near `0x8130be`.

There is no bounds check. A kernel large enough to reach that address overwrites
the loader while the loader is still running, and the jump lands in kernel data.
Nothing prints, because the code that would print has just been replaced.

The usable ceiling is therefore about 7.0 MB:

```
0x813000 - 0x100000  =  7.07 MB of protected-mode kernel
```

That number decides what CEFDK is able to start. The
stock x86 `i386_defconfig` builds a kernel that supports every PC ever made,
and it exceeds the window on its own before any initramfs.

Getting under it means an external initramfs rather than an embedded one, XZ
compression, size optimization, and no loadable modules at all. Two of those
are forced rather than chosen:

- **`CONFIG_MODULES=n`.** On i386 with a musl toolchain, modpost fails because
  `.ko` files are compiled with the stack protector while `__stack_chk_guard`
  is not exported to modules.
- **`CONFIG_STACKPROTECTOR=n`.** The toolchain's canary disagrees with i386 SMP
  setup, and `__stack_chk_fail` panics inside `do_idle` on the secondary CPU.

Linux 7.1.8 fits in 4.82 MB that way, about 2.2 MB clear.

For a while that headroom decided every feature too. Building the board x86_64
costs about 7 MB on its own, and the [SGX driver](/log/the-impossible-gpu/)
another 1.25 MB, most of it DRM core rather than the driver, so the window was
full before the interesting parts went in.

It is not the ceiling any more. CEFDK starts a lean bootstrap kernel carrying
just enough to reach p1, and `S00kexec` kexecs the real kernel from there before
any service runs. kexec has no size limit, so the real kernel builds in DRM, the
SGX545 driver with its microkernel linked into the image, and the CE5300 KMS
driver. The 7 MB figure now bounds only the kernel CEFDK hands off from, and the
[boot chain](/ea/boot-chain/#what-that-forces) covers the handoff.

## The legacy UART runs at eight times standard

The CE5310's `0x3f8` UART is clocked at 14.7456 MHz, eight times the 1.8432 MHz
a PC UART is assumed to have.

A mainline kernel asked for 115200 computes its divisor from the standard clock
and drives the wire at 921600. CEFDK knows the real figure and prints correctly
at 115200, so the firmware banner is clean and the kernel that follows it is
garbage.

The device tree carries `clock-frequency = <14745600>` to fix it. Without that
property, `console=ttyS0,14400` also works, because divisor 8 against the real
clock lands on a true 115200.

## Most PCI BARs are never programmed

CEFDK assigns BARs only for the devices it uses itself. Everything else comes up
with BAR 0 at `0x00000000`, and the kernel cannot `ioremap` an address of zero.
The drivers bind and the hardware stays dark: `ath9k` and `e1000` both probe,
and neither produces an interface.

`pci=realloc,nocrs` tells the kernel to assign the BARs itself rather than trust
the firmware map. It is baked into `CONFIG_CMDLINE` with `CMDLINE_EXTEND`.

Neither this nor the UART clock is a Linux bug. The firmware did a partial job
in both cases and announced neither.

## Why the board configs are composed rather than copied

Buildroot has no include mechanism for defconfigs, so the build script
concatenates them: a common file for every board, then the EA family base, then
whichever feature sets the board names in `ohc.features`, then the board's own
file. Kconfig takes the last assignment, so a board extends or overrides shared
settings by coming later in the stream.

Against a 7 MB ceiling, that makes a feature's kernel cost one line in a text
file, and makes reclaiming the space one line as well.
