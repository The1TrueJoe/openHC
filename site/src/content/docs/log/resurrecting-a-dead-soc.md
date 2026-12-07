---
title: Resurrecting a dead SoC
topic: Kernel
summary: Mainline deleted the DM355 in v6.2. Four files bring it back, and the IO it was built for sits on balls that power up muxed to a camera port the board never populated.
description: Linux 7.1.8 on the TI DaVinci DM355, and the pinmux that decides whether its relays exist.
sidebar:
  order: 8
  label: Resurrecting a dead SoC
---

The IO Extender V1 is the board this project started for. It is also the only
one whose SoC no longer exists in Linux. Mainline dropped TI DaVinci DM355
support around v6.2.

What got removed was only the SoC glue. Five files, four of which this board
needs:

| File | Role |
|---|---|
| `arch/arm/mach-davinci/dm355.c` | device base addresses, clock wiring, pinmux, timers |
| `drivers/clk/davinci/psc-dm355.c` | power-sleep-controller clock data |
| `drivers/clk/davinci/pll-dm355.c` | PLL clock data |
| `drivers/irqchip/irq-davinci-aintc.c` | the AINTC interrupt controller |

Every peripheral driver the board needs is still in 7.1. `gpio-davinci`,
`ti-aemif`, `davinci_nand`, `dm9000`, `8250`, `edma`, `i2c-davinci` and
`davinci_wdt` are all maintained, because the da850 platform keeps the whole
DaVinci subsystem alive. The frameworks the deleted files slot into are intact.

## Mainline's mach-davinci is device-tree only

The board-file infrastructure `dm355.c` relied on went out with it: common
init, mux, board-file clock and IRQ wiring. Every peripheral driver the board
needs already carries a DT binding, because da850 proves it.

Stock U-Boot 1.2.0 passes ATAGS and cannot hand over a DTB.
`CONFIG_ARM_APPENDED_DTB` with `CONFIG_ARM_ATAG_DTB_COMPAT` appends the DTB to
the zImage and folds the ATAG cmdline and memory tag in. Wrapped as a legacy
uImage, the stock bootloader needs no changes.

## The timer clock is behind the power controller

Two properties of this SoC pull against each other.

The DM355's timer clock sits behind the PSC, which is a late platform driver
rather than something available at `time_init`. da850 never meets this: its
timer clock is `pll0_auxclk`, and pll0 is declared early.

A board-file timer takes fixed IRQ numbers. A DT AINTC allocates a dynamic IRQ
base, so a hardcoded timer IRQ of 32 does not match the domain.

Giving the DM355's PLL1 an early declaration, the way da850 does for pll0,
exposes `pll1_auxclk` before the PSC is up. The DT timer node points its
`clocks` there. Timer and every IRQ then resolve through DT and AINTC together.

The console UART sidesteps it with a fixed `clock-frequency`. That number comes
off the live 2.6.28 box, where `/proc/davinci_clocks` reports `UART0 24000000`.

The AINTC needed one real change rather than a restore. The v6.1 driver was
board-file only and created its interrupt domain with a NULL of_node, so DT
nodes could not name it as `interrupt-parent`. The DT path creates an
of_node-backed domain instead, modelled on the surviving cp-intc driver.

## GPIO has to be banked, or the Ethernet never probes

With `ti,davinci-gpio-unbanked = <0>` and seven bank IRQs wired to AINTC,
everything resolves. In unbanked mode the driver registers no IRQ domain at
all. `dm9000` names the GPIO controller as its interrupt parent, so it cannot
resolve its interrupt and fails with `-517`, "IRQ index 0 not found". The error
names an IRQ. The cause is a domain that was never created.

libgpiod 1.6.4 wants the v1 character-device ABI, `CONFIG_GPIO_CDEV_V1`, which
defaults off in 7.1.8. Without it `gpioset`, `gpioget` and `gpioinfo` all
return `EINVAL`.

## The relays are wired to a camera port

`gpiochip0` exposes 104 lines. Driving the relay lines changes the register
bits and produces no click, because on this board those balls are not connected
to the GPIO block.

The relays (GIO88 to GIO95), two contacts and the front data and link LEDs
share DM355 balls with the camera and video ports. The IO Extender populates
neither. U-Boot leaves those balls muxed to video-in and video-out, so a GPIO
write lands on a peripheral that has nothing attached to it.

Two register writes, per the DM355 TRM, move them:

| Register | Address | Write | Effect |
|---|---|---|---|
| PINMUX0 | `0x01c40000` | `0x00007955` | GIO86 to GIO95 to GPIO (relays 88 to 95, contacts 86/87) |
| PINMUX1 | `0x01c40004` | `0x0014416A` | GIO75/76 to GPIO (data/link LEDs) |

The PINMUX1 write has to preserve bits `[5:0]`. Those are PWM0/1/2, the status
and power LEDs, already muxed and driven by U-Boot. Clobbering them trades two
working LEDs for two others.

With the mux corrected, all eight relays click and the data and link LEDs
light.

One property of this GPIO block makes that harder to confirm than it sounds.
DM355 `IN_DATA` does not read back output pins. A line driven high reads as 0
on the input register. There is no software verification of an output on this
SoC: a relay is confirmed by ear and an LED by eye.

## The FPGA holds the ports the product is named for

The four RS-232 ports and eight IR outputs live behind a Xilinx FPGA on the
memory bus at `0x04000200`, unprogrammed on a netbooted kernel. The serial
ports are stock 16550As at `+0x40/50/60/70` and work the moment it is loaded.

Loading it is a Xilinx slave-serial bit-bang over seven GPIOs, a portable
protocol that runs entirely in userspace with libgpiod. The image is on the
unit's own NAND.

## Where the GPL drop stops

Control4's disclosure includes the board files, the headers and the U-Boot FPGA
loader. It leaves out the `c4fpga.c`, `c4gpio.c` and `c4irout.c` driver bodies.

That is partial compliance. It is not a blocker, because the digital IO needs
no driver and both the loader protocol and the register windows are documented
in the board file that was published. It is worth recording plainly.
