---
title: EA-5
description: The EA-5 ("garmadon"), what it adds over an EA-3, the audio FPGA, and what openHC does with it so far.
sidebar:
  order: 3.5
---

The EA-5 is the EA-3's platform (CE5300, CEFDK, TM4C IO-MCU, EM357 Zigbee) with
a bigger IO panel and a different audio section. Board: **GARMADON MAIN BOARD,
100-00257 rev C**. openHC builds it as two boards: `ea5-v1` (internal
Wi-Fi) and `ea5-v2` (no radio). Everything else is the EA-5 model
(`board/ea/ea5/`).

**EA-5 v1** (`type 3, rev 4`) persistently installs over SSH (`ohc-flash`) and
boots openHC Linux 7.3.3 (`ohc_kexec=1`) with the audio FPGA (internal DMA and
matrix loopback), both ADAU1451 I²C codecs, IO-MCU kernel driver, Wi-Fi,
Bluetooth LE, LM75 sensor, SGX545/DRM probe and writable `/dev/mtd0` verified
on hardware (see [Measured on an EA-5 v1](#measured-on-an-ea-5-v1)). CP2108
Zigbee and DB9 serials (#240) and `iod` finding the line-discipline IO-MCU (#239)
were checked on the same board before they merged, and re-verified on
`852b079-dev` together with physical output mapping (`Analog 1` on rear
`AUDIO OUT 1`, `Coax 1` on rear `DIGITAL AUDIO OUT 1`, `Analog 2` on rear
`AUDIO OUT 2`, leaving `Coax 2` on `DIGITAL AUDIO OUT 2`) and the `ltc1695` fan
driver (#243).
**EA-5 v2** has not been tested on hardware yet. The remaining items are tracked
on [issue #128](https://github.com/The1TrueJoe/openHC/issues/128).

## Panel

| | |
|---|---|
| IR | 8 jacks + front blaster + front receiver. **IR 1 and 2 are also serial 3 and 4** |
| Serial | SERIAL 1/2: two DB9s with flow control on internal CP2108 (`10c4:ea71`) `if01`/`if02` (`if00` is Zigbee, `if03` unused) |
| Relays / contacts | 4 / 4 |
| Network | ETHERNET IN + 4-port gigabit switch (BCM53125) |
| Audio in | 2 stereo analog (AK5388), 2 coax S/PDIF |
| Audio out | 2 stereo analog (AK4490 ×2), 2 coax S/PDIF, HDMI |
| Storage | 1 USB, 1 eSATA |
| Wi-Fi / BT | V1: AR9462 mini-PCIe (`168c:0034`, `ath9k`, 2.4 + 5 GHz) + AR3012 USB Bluetooth (`0cf3:3004`, `ath3k`/`btusb`, BLE works). V2: no internal radio |

## GPIO

`setup_gpio_ea5()` in stock `c4_gpio_config` adds only `usb_3_reset` (28, high)
to the common set; it drops the EA-3's `poe_type` and `ac_pwr`. `n_fpga_reload`
(57) stays high: low reloads the FPGA from its PROM. At shutdown stock mutes the
DACs through the FPGA (control register bit 17), not GPIO 61.

## The audio FPGA

A Xilinx **Spartan-6 XC6SLX45T** on PCIe (`02:00.0`, `10ee:0007`). It configures
itself from its own PROM at power-on: an XCF16P on board revisions ≤ 4 (stock
reprograms it over JTAG from `garmadon-fpga-45t-rev7.xsvf`), SPI flash after that
(`garmadon-fpga-45t-spi-rev8.bin`, written by a package postinst). **openHC never
writes either**, so it ships no bitstream.

What it does:

- **DMA**: four stereo pairs each way between host memory and the FPGA. Per
  pair and direction the host gives it one block's address; it moves the block,
  interrupts, and takes the next address.
- **Matrix**: 32 outputs × 32 inputs of 16-bit gains, 0.1 dB a step,
  `0x30F` = 0 dB, 0 = off.
- **S/PDIF**: it receives and transmits both coax pairs itself.
- **DACs**: soft mute (bit 17) and power-down (bit 14) of the control register.

Registers (BAR0), from the GPL `ninjago_fpga.c`:

| Offset | |
|---|---|
| `0x00` | revision (`0xffff`: PROM not programmed) |
| `0x04` | status |
| `0x08` | control: bit 17 DAC soft mute, bit 14 DAC power-down |
| `0x0c` | buffer control: 8 bits per pair, playback `[3:0]`, capture `[7:4]`; bits 1:0 sample size (1/2/3 = 16/24/32), bit 2 start |
| `0x10` | IRQ enable: capture pair *p* = bit *p*, playback = bit *p*+8 |
| `0x14` | IRQ status (write-1-to-clear up to rev 4, auto-clear after) |
| `0x30`–`0x40` | debug counters |
| `0x84` / `0xa4` | capture / playback block size, in dwords |
| `0x90 + 4p` / `0xb0 + 4p` | capture / playback DMA address for pair *p* |

BAR1 is the FPGA's own buffer (its length / 4 / 4 blocks is the block size,
trimmed to a multiple of 24 bytes); BAR2 is the matrix, `(32·out + in)·2`.

Matrix ports:

| Index | Input | Output |
|---|---|---|
| 0–7 | host playback pairs 0–3 | host capture pairs 0–3 |
| 8–15 | ADC 1, ADC 2, S/PDIF in 1, S/PDIF in 2 | DSP 1 inputs 1–4 |
| 16–23 | DSP 1 outputs 1–2, DSP 2 outputs 1–2 | DSP 2 inputs 1–4 |
| 24–27 | n/a | DAC 1, DAC 2 |
| 28–31 | n/a | S/PDIF out 1, S/PDIF out 2 |

Stock routes every output through a DSP: each ADAU1451 runs two chains, the
first to its DAC and the second to its S/PDIF out, fed from its ADC, its S/PDIF
in and two host pairs.

## The DSPs

Two ADAU1451s on i2c-3 at `0x38` and `0x39` (stock `adau1451x2`), one per zone,
both running one program (`ea5-1451.bin`, "Garmadon Rev10 DSP 48K"). It is not
the EA-3's: two complete output chains per chip (volume, tone, loudness,
balance, 10-band EQ, each twice), no input mixer (the FPGA does that), and a
DSP bypass. The tone and EQ coefficient tables are byte-identical to the EA-3's.

The register init, from SigmaStudio's defaults compiled into stock
`ea5_dsploader`:

| Register | Value | |
|---|---|---|
| `PLL_CTRL0/1`, `PLL_CLK_SRC` | `0x60`, `0x03`, `0x01` | as the EA-3: 24.576 MHz MCLK → 294.912 MHz |
| `MCLK_OUT` | `0x0006` | off |
| `POWER_ENABLE0` | `0x1fff` | |
| `ASRC_MUTE` | `0x0400` | every ASRC open (the EA-3 mutes 1–7) |
| `CLK_GEN2_M`, `CLK_GEN3_M/N` | `6`, `5`/`1` | |
| `MP6_MODE`, `MP7_MODE`, `MP7_WRITE` | `5`, `5`, `1` | |
| `ASRC_INPUT0`, `ASRC_INPUT7` | `0xa1` | SDATA_IN3 ch 40/41 |
| `ASRC_OUT_RATE0/7` | `1` | |
| `SOUT_SOURCE0–23` | `2` | |
| `SERIAL_BYTE_0_0`, `_1_0` | `0x0001` | inputs 0 and 1 in TDM (the FPGA's pairs) |
| `SERIAL_BYTE_3_0` | `0x6c00` | as the EA-3 |
| `SERIAL_BYTE_4_0`–`_7_0` | `0x0400` | the four outputs |
| `START_PULSE` | `8` | |

No EA-5 DSP program exists in openHC yet, so the DSPs are left as they come up.

## What openHC does

- **Card `openhcea5`** (`snd-soc` driver `ea5-fpga`): one PCM per FPGA pair, each
  playback and capture, 48 kHz, S16/S24_3LE/S32. `control4,link-names` in
  `ea-audio-fpga.dtsi` names them `Analog 1`, `Coax 1`, `Analog 2` and `Coax 2`
  (`ohc_analog1`, `ohc_coax1`, `ohc_analog2`, `ohc_coax2`; capture `ohc_in_*`).
  The DSPs are on the card as aux devices, controls prefixed `Zone 1` / `Zone 2`.
- **Routing, DSPs bypassed**: PCM 0 (`Analog 1`) analog 1 (verified on rear
  `AUDIO OUT 1`), PCM 1 (`Coax 1`) coax 1 (verified on rear `DIGITAL AUDIO OUT 1`),
  PCM 2 (`Analog 2`) analog 2 (verified on rear `AUDIO OUT 2`), PCM 3 (`Coax 2`)
  coax 2 (remaining S/PDIF transmit pair), in and out. The DSP inputs get
  stock's routing, so a program can be switched in later.
- **`Matrix N Volume`**: one control per matrix output, 32 values (one per
  input), so any route can be changed with `amixer`.
- **DAC mute** follows playback: unmuted while any playback runs.
- `/sys/kernel/debug/ea5-fpga` dumps the registers.
- **Switch**: `lan0` to `lan4` in `ea5.dtsi`; which port is which jack is
  unverified.
- **Combo jacks**: IR 1 / Serial 3 and IR 2 / Serial 4, see
  [combo jacks](/shared/io-mcu/#combo-jacks).
- **Fan**: an LTC1695 at `i2c-0` `0x74` on the v1, with openHC's `ltc1695`
  driver on `ea.dtsi`'s curve, see [fan](/ea/fan/#ea-5-v1-ltc1695-smbus-fan-controller).
- **USB serial**: the CP2108's `if00` is the Zigbee NCP, `if01`/`if02` the DB9s
  (`/dev/ohc/serial/1` and `2`, with modem lines); the combo jacks are 3 and 4.

Not done: sweeping sub-30% fan levels, a physical DB9 loopback, an EA-5 DSP
program, sample rates other than 48 kHz, `Coax 2` output and analog/coax
capture jack order, HDMI monitor and switch port-to-jack verification, eSATA
SoC AHCI enable (see below), and end-to-end return-to-stock verification.

## Measured on an EA-5 v1

Live measurements from one **EA-5 v1** (`GARMADON MAIN BOARD, 100-00257 rev C`,
stock OS `3.3.2.651066-res` / kernel `3.12.74`, then installed over SSH with
`ohc-flash` to openHC `2ea0f6e-dev` and `852b079-dev`, Linux 7.3.3 `x86_64`,
`ohc_kexec=1`):

| Area | Verified fact |
|---|---|
| SoC & IDs | `Intel(R) Atom(TM) CPU CE5335 @ 1.60GHz` (2C/4T, flags `lm vmx ssse3`); `/proc/c4board`: `ea5`, type `3`, rev `4`; straps `0x34`; CEFDK `ninjago-36-36-36` (`09/14/22`) |
| Secure boot | Stock `/proc/hostinfo` prints `Secure Boot: Enabled`, `Secure Firmware: Enabled`; DFX `01:0b.7` BAR0 `+0x60 = 0x018DB335` (bit 0 set). `install_ramboot` appends MFH item `[11]` cleanly (stock `count=11`, `0x91200` free, `0xa0f1c=0x01` → `0x00`) |
| RAM & flash | 2048 MB DDR3; stock e820 reserves `0x0c800000–0x7fffffff` (identical to EA-3 v2); openHC `MemTotal: 1783388 kB` (`free -m`: 1741 MB total, 1649 MB available). eMMC `SEM08G` (`p1` 5.9 GB after growfs, `p2` 1 GB `recfs` untouched). SPI-NOR `S25FL128S` (16 MiB, 64 KiB erase) exposed as `/dev/mtd0` |
| Audio FPGA | Stock `fpga_flash` reports **45T FPGA (`0x4028`)**, rev 7 (XCF16P PROM path for rev ≤ 4). `ea5-fpga` binds `02:00.0` `10ee:0007`: rev 7, 4080-byte blocks (`0x3fc` dwords), PCI-MSI IRQ 48 firing cleanly. `control`: `0x0d68b80c` playing vs `0x0d6ab80c` idle (`BIT(17)` DAC soft mute); `status = 0x000f0000` with no S/PDIF cable |
| FPGA formats & matrix | Internal matrix loopback (`out0/1 ← in0/1`, 1 kHz/2 kHz at 48 kHz): `S16_LE`, `S24_3LE` (packed), and `S32_LE` (**24-bit left-justified**; right-justified input measures `-48.16 dB`, capture LSB always `0x00`) all loop back at `-0.00 dB`, `0.000%` THD+N on 24/32-bit. Gain scale confirmed: `0x30f` (783) = `0.00 dB`, `723` = `-6.00 dB`, `583` = `-20.00 dB`, `0` = mute (`-∞ dB`). Idle capture: `DEV=0` and `DEV=2` carry 24-bit analog ADC noise floor; `DEV=1` and `DEV=3` read zero (unlocked S/PDIF). Physical playback verified (direct `S32_LE` 48 kHz): `Analog 1` (`DEV=0`, DAC 1) = rear `AUDIO OUT 1`, `Coax 1` (`DEV=1`, S/PDIF 1) = rear `DIGITAL AUDIO OUT 1`, `Analog 2` (`DEV=2`, DAC 2) = rear `AUDIO OUT 2` (`Coax 2` on `DEV=3` is the remaining S/PDIF 2 pair; capture jack order unverified), idle reboot transient inaudible on a line-in amplifier |
| DSPs & I²C | `i2c-3`: `0x38` and `0x39` both bind `adau1451_c4` with no errors (DSPs bypassed until an EA-5 DSP program exists). `i2c-0`: `0x48` `lm75` (bound), `0x68` `ds1339` RTC (unprobed; `rtc_cmos` provides `rtc0`), `0x74` **LTC1695 SMBus fan controller** (confirmed by stock `c4faultd.log` and live test) |
| USB-serial (CP2108) | `10c4:ea71` on internal EHCI `0000:01:0d.2` (rear USB is `0000:01:0d.1`, `gpio_oc=97`, `gpio_pwr=44`): `if00` = EM357 Zigbee (with #240 udev rule: updated `4.7.2.0 → 6.7.8.0` EZSP v8 at 57600 baud, `zigbee-bridge` formed a network), `if01` = DB9 `RS-232 port 1`, `if02` = DB9 `RS-232 port 2` (loopback untested), `if03` = unused |
| IO-MCU | Clean-room `openhc-1.0.0+30ff0493` flashed over `ttyS1` (8250_pci, 460800 baud), `27 of 27` pin entries applied, `online=1`; all 4 relays click; 4 open contacts read raw GPIO `0`; 9 IR emitters + receiver exposed; `ttyOHC0` `mode` toggles `ir ↔ serial` |
| Radios, GPU, thermal | `ath9k` (`wlan0`) scans 2.4 GHz and 5 GHz; AR3012 (`0cf3:3004`, `01:0d.0`) loads `ath3k` firmware and `bluetooth-bridge` publishes live BLE scans; `powervr_sgx` (`SGX545 1.0.14`, `ukernel-v0.2.4`) + `ce5300-drm` + `ce5300-hdmi-audio` probe (monitor untested); `lm75` + 6 front LEDs + `id-button` present; **fan is NOT on `pwm-2`** (100% PWM for 20 s had no effect): it is driven by the **LTC1695** at `i2c-0 0x74` (live-verified on `852b079-dev`: `ltc1695` binds `hwmon1` and `ltc1695-fan`, `sysmond` manual UI control spins the fan by ear, `pwm1 = 77` and `255` report `fan1_fault = 0`); `e1000` fixed/rgmii 1 Gbps up (`b53_spi` `ohc.switch=1` untested) |
| eSATA (`00:0e.0`) | Enumerates as **IDE mode `8086:0c80`** (`class 0x01018a`, PCI `MAP` reg `0x90 = 0x00`, `PCS` `0x92 = 0x8003`, BAR5 `io 0xe000`) under CEFDK `autoscript` `bootlinux` vs stock's **AHCI `8086:0c82`** (`class 0x010601`, `PORTS_IMPL=0x3`). On live `852b079-dev` (#244), writing PCI `0x90 = 0x40` alone leaves `0x0c80` / `0x01018a` unchanged: CEFDK's normal boot path configures SATA earlier in SoC init, so switching `00:0e.0` to AHCI from `bootlinux` still needs that SoC register sequence identified |

## Bring-up

The work list (identity and boot, the audio FPGA, the DSPs, the switch, the
IO-MCU, the DB9 serial ports and the rest) is
[issue #128](https://github.com/The1TrueJoe/openHC/issues/128). On an untested
revision (such as EA-5 v2), netboot first so nothing is written.
