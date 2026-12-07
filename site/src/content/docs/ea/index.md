---
title: The EA family
description: Intel CE5310 controllers, what they share, how they differ, and how the tree is organised around that.
sidebar:
  order: 1
  label: Family overview
---

EA-1 and EA-3 are **the same computer**. Same Intel Atom CE5310, same ~1.5 GB of
RAM, same 7.6 GB eMMC with the same partition layout, same CEFDK build, same
board codename `ninjago`, and byte-identical IO-MCU firmware. The kernel version
string on both is `3.12.74 #8-140-ninjago.1`.

The whole difference is which peripherals are populated, and one fuse.

That's why EA3 support in this tree is a **board profile rather than a port**,
and why the variants are composed rather than copied.

## The variants

| Board | Wi-Fi | Switch | PoE | Secure boot | Status |
|---|---|---|---|---|---|
| **ea1-v1** | ath9k | n/a | n/a | **blown** | **proven**: netboots, shell, Wi-Fi + SSH |
| **ea3-v2** | n/a | BCM53125 | yes | **blown** | **proven**: persistent self-boot from eMMC |
| ea1-v2 | ath9k | n/a | n/a | ? | builds; boot differences unconfirmed |
| ea1-v2-poe | n/a | BCM53125 | yes | ? | builds, never booted |
| ea3-v1 | ath9k | BCM53125 | yes | ? | builds; a v1 board ran the ea3-v2 image until 2026-11 |
| ea5-v1 | ath9k | BCM53125 | ? | ? | builds, never booted |
| ea5-v2 | n/a | BCM53125 | ? | ? | builds, never booted |

The tree follows the hardware: `board/ea/common/` for the family,
`board/ea/<model>/` for what every variant of a model has (its device tree, its
features, its `board.env`), and `board/ea/<model>/<board>/` for the few lines a
variant changes, usually just whether it has Wi-Fi. Kconfig, overlays and
`board.env` take the last assignment, so each layer only states differences. See
[board configuration](/ea/board-config/#layout).

## The identity straps

Seven GPIO lines, `board_id0..6`, aren't an opaque board number. They split
into the two values the kernel exports:

```
board_id0..3  ->  revision   1,0,0,1 = 9   ( = /proc/c4board/revision )
board_id4..6  ->  type       0,1,0   = 2   ( = /proc/c4board/type     )
```

**Type 1 is an EA1, type 2 is an EA3, type 3 is an EA5**, with the low nibble
carrying the PCB revision. The straps are wired on the board, so they read the
same whatever OS is installed:

| Straps | Type | Revision | Board | Read off |
|---|---|---|---|---|
| `0x15` | 1 | 5 | ea1-v1 | `/proc/c4board` on stock |
| `0x26` | 2 | 6 | ea3-v1 | the straps, on a unit with the AR9462 Wi-Fi card |
| `0x29` | 2 | 9 | ea3-v2 | `/proc/c4board` and the straps, same unit |
| `0x34` | 3 | 4 | ea5-v1 | `/proc/c4board` on stock |

ea1-v2, ea1-v2-poe and ea5-v2 haven't been read yet.

On openHC, `ohc-hw straps` reads them. Each measured board's `.dts` carries its
ids as `control4,board-type` and `control4,board-revisions`, and `ohc-ea-hw`
checks the straps against them at boot. A mismatch means the image is for another
board, and it is logged as a warning. The flasher reads the straps too, and trusts
them over the board name the installed image carries.

## Two differences that actually shape the build

### Secure boot

The CEFDK signature fuse is **blown** on both the EA3 board v2 and the EA1 rev 5,
so the eMMC normal-boot path rejects unsigned kernels.

It takes over anyway, because the shell's `bootlinux` command doesn't verify and
CEFDK's `script` autorun runs *before* the verifying path. See
[secure boot and the takeover](/ea/secure-boot/).

### Peripherals

**The EA3 has no Wi-Fi at all.** The EA1 uses ath9k as its reachability path; the
EA3 comes up on wired Ethernet with mainline `e1000`.

**The EA3 has a BCM53125 managed switch on SPI** behind the MAC, which the EA1
does not. The e1000 MAC doesn't talk to a PHY. It runs a fixed RGMII link
into the switch. See
[Ethernet and the switch](/ea/switch/).

## What is common, and where it lives

`board/ea/common/` carries everything the family shares:

```
ea/common/common_defconfig       the EA half of the config
features/                 composable feature sets: wifi, emmc, switch, audio, sgx
linux/                    common.fragment + per-feature fragments
patches/linux/            edits to upstream: i2c-pxa, serial, e1000 fixed link,
                          ssp, ehci, x86 built-in device tree
post-image.sh             wraps the bzImage in the CEFDK container
firmware/dsp/             the ADAU1451 program and parameters
kernel/arch/x86/boot/dts/ the shared device trees: SoC, switch, codecs, LEDs,
                          GPIO names + reset lines, LM75, framebuffer
kernel/drivers/           gpio-intelce, pwm-ce5300, the boot SPI-NOR controller
kernel/sound/             the CE5300 I2S + ADAU1451 drivers
```

Two of those patches exist because mainline is *almost* right for this SoC and
the gap is silent rather than loud:

- **`gpio-intelce`** replaces mainline's `gpio-sodaville`, which exposes only 12
  lines for this controller. Three of the EA3's six LEDs sit above that, which is
  exactly why the front panel was unreachable on a mainline kernel.
- **`i2c-pxa-pci`** hardcodes three I²C controllers for this platform. The CE5300
  has four, and the audio codec is on the fourth. See
  [audio](/ea/audio/).

## Subsystem pages

- [Boot chain](/ea/boot-chain/): SPI-NOR to CEFDK to a kernel in a raw
  eMMC container, the 7 MB copy window, and the kexec handoff past it.
- [Bootloader access](/ea/bootloader-access/): the `C4_COOKIE` protocol
  and the unlocked shell. The core how-to.
- [Secure boot](/ea/secure-boot/): the fuse, and the autoscript takeover.
- [EA-1 recon](/ea/ea1/) and [EA-3 recon](/ea/ea3/): live pulls.
- [Ethernet and the BCM53125](/ea/switch/): including a measured port map.
- [Audio](/ea/audio/) and the
  [CE5300 register map](/ea/audio-regmap/).
- [Graphics](/ea/graphics/), the SGX545, which works.
- [Display registers](/ea/display/), the VDC, HDMI transmitter and display PLL, mapped for a KMS driver.
- [HDMI CEC](/ea/hdmi-cec/), and why it isn't where anyone would look.
- [Fan and thermal](/ea/fan/): the kernel runs the fan from the device tree;
  the 100 kHz PWM, the curve, manual control and the 95 °C poweroff.
