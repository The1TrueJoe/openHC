---
title: Device tree
description: How the EA board device trees are put together, the CE5300 PCI map they hang off, and the evidence behind each node.
sidebar:
  order: 14
---

Every EA kernel carries its board's device tree built in (`BUILTIN_DTB`, shared
patch 0015), picked by `CONFIG_BUILTIN_DTB_NAME`, which `build.sh` sets to the board name.
The shared sources are in `board/ea/common/kernel/arch/x86/boot/dts/`; each model
has its `<model>.dtsi` in `board/ea/<model>/` and each variant a short `.dts` in
`board/ea/<model>/<board>/`. The `.dtsi` files keep only one-line
comments; this page holds the background.

## Layout

| File | What it describes |
|---|---|
| `ce5300.dtsi` | The SoC: UARTs, the PCI functions board devices hang off, the boot flash. |
| `ea.dtsi` | What every EA board shares: framebuffer, LEDs, ID button, common GPIO hogs, rear USB power, heatsink sensor, fan and thermal zone, the IO-MCU. |
| `<model>.dtsi` (in `board/ea/<model>/`) | One per model: everything every variant of it has. Its IO-MCU jacks, relays and contacts, its switch ports, model-only lines, and the includes for the features the whole model has (`ea-switch`, `ea-audio-dsp`, `ea-audio-fpga`). |
| `<board>.dts` | One per variant: the model's `.dtsi`, `ea-wifi.dtsi` where there is a radio, ports for a variant-only switch, and `ea-gpio-names.dtsi` last. |
| `ea-wifi.dtsi`, `ea-switch.dtsi`, `ea-audio-dsp.dtsi`, `ea-audio-fpga.dtsi` | One per feature, with that feature's hogs. |
| `ea-gpio-names.dtsi` | `gpio-line-names` for all 128 lines. **Included last.** |

A board's `.dts` includes its model, then the feature files, in the same list as
its `ohc.features`, then `ea-gpio-names.dtsi`. A board without a feature never
gets that feature's nodes or drives its lines.

## How PCI devices get nodes

ACPI still owns the platform: CPUs, interrupts and PCI routing. The kernel's
`arch/x86/kernel/devicetree.c` only takes those from a tree when ACPI is
disabled. The tree exists to hang board devices off PCI functions.

A PCI device gets a node when one sits under its bus's node with `reg = <devfn>`.
`pcibios_get_phb_of_node()` finds the root bus by `device_type` + `bus-range`,
and `pci_set_of_node()` finds each device by the devfn in `reg[0]` (bits 15:8;
the bus bits above are informational). The PCI nodes have **no `compatible`** on
purpose: the PCI ids already bind the drivers, and a `compatible` on the root
node would make `of_platform_default_populate()` create a stray platform device.

The root's `ranges` (32-bit memory, identity-mapped at `0x80000000`) is
informational too. ACPI assigns the windows and nothing translates through these
nodes.

## The CE5300 PCI map

The layout follows the kernel's `arch/x86/platform/ce4100/falconfalls.dts`,
which the CE5300 keeps for the functions used here. Every devfn below was
measured with `lspci -tvnn` on an EA3; the A/V bridge sits at `00:01.0` as on
falconfalls.

| Function | ID | Driver | Node | Notes |
|---|---|---|---|---|
| 00:01.0 | 8086:0700 | n/a | `pci@1,0` | A/V bridge to bus 1 |
| 01:06.2 | 8086:2e60 | ce5300-i2s | `audio` | See [audio](/ea/audio/). |
| 01:0b.0 | 8086:2e66 | (none) | `serial@b,0` | UART1's PCI face. **Disabled**, see below. |
| 01:0b.1 | 8086:2e67 | gpio-intelce | `gpio` | 4 banks × 32 lines, base 0 |
| 01:0b.2 | 8086:2e68 | i2c-pxa-pci | `i2c@b,2` | Four adapters, one per BAR |
| 01:0b.4 | 8086:2e6a | spi-pxa2xx-pci | `ssp` | `CE5X00_SSP` via patch 0009 |
| 01:0b.6 | 8086:089f | pwm-ce5300 | `pwm` | The CE5300's own; not on falconfalls. Also measured on an EA1. |
| 01:0c.0 | 8086:2e6e | e1000 | `gbe` | phylink: `fixed-link` to the switch (the DSA conduit) or the EA1's RTL8211E (patches 0022-0024). |
| 01:0d.1 | 192e:0101 | ehci-pci | `usb_rear` | TDI host, patch 0014. The rear USB port. |
| 01:17.0 | 8086:08a0 | spi-ea-ce5xx | `bootflash` | Not on falconfalls; devfn from `lspci` on an EA1. |

`01:0d.0` and `01:0d.2` (the Zigbee CP2104) need no node.

**I²C.** `i2c-pxa-pci` makes one adapter per BAR, and its children are matched
by BAR index (patch 0001). The fourth adapter (BAR3, `0xdffe0e00`) carries the
audio DSP. The `i2c0`–`i2c3` aliases fix the adapter numbers, because
`i2c-pxa` takes them from aliases when it probes from DT, and both userspace
(the LM75 on `i2c-0`) and the audio machine driver (`adau1451.3-0038`) name buses
by number.

**SSP and boot flash.** For both SPI controllers the PCI device *is* the
controller, so their children are the SPI devices. The SSP carries the switch;
the boot flash is a separate, dedicated controller (see
[boot chain](/ea/boot-chain/#the-boot-spi-nor-is-now-writable-from-linux)).

**PWM.** The driver registers its chip against the PCI device, so the pwm core
finds it through the `pwm` node. It has no `of_xlate` of its own, so specifiers
are parsed by `of_pwm_xlate_with_flags`: `<channel period-ns flags>`. The
CE5300 PWM has four channels on one BAR.

## UARTs

The SoC's three GEN3 UARTs are an XScale/PXA block (`GEN3_serial` in Control4's
kernel), clocked at 14.7456 MHz. One PCI function, 01:0b.0 (`8086:2e66`), has a
BAR per UART, and the same UARTs also decode at the legacy I/O ports. Measured
on an EA-3 by writing each port's scratch register and reading it back through
the BARs:

| BAR | Legacy port | Linux | Use |
|---|---|---|---|
| 0 (`0xdffe0200`) | 0x3F8 | `ttyS0` | Console |
| 1 (`0xdffe0300`) | 0x2F8 | `ttyS1` | The IO microcontroller (line discipline, `/dev/ohc/io-mcu`) |
| 2 (`0xdffe0b00`) | 0x2E8 | none | Unused |

- **`8250_pci` drives them, with their interrupt.** Its CE4100 entry
  (`pbn_ce4100_1_115200`) registers BAR0 and BAR1 as XScale ports at the right
  clock. The IRQ is the DSDT's `_PRT` link `LUAR` (GSI 38), shared by both.
  The tree has no node for 01:0b.0 at all.
- **The legacy COM slots are kept, but not probed.** The legacy table's 0x3F8
  and 0x2F8 entries are the same two UARTs, on ISA IRQs that never fire here.
  `SERIAL_8250_RUNTIME_UARTS=2` keeps two slots: 0 would not work, because the
  8250 core does not register at all with no slots. `reserve=0x3f8,8,0x2f8,8`
  on the built-in command line takes the I/O ranges first, so the legacy probe
  cannot claim them and both slots stay empty (`PORT_UNKNOWN`). `8250_pci`
  then fills them in BAR order: `ttyS0`, `ttyS1`. `earlycon` still writes to
  0x3F8, which needs no region.
- **BAR2 gets no tty.** The CE4100 entry counts two ports; the CE5300's third
  UART is not wired to anything openHC uses.
- **0x3E8 (the power PIC, stock's `ttyS2`) has no tty either.** It was a legacy
  table port; nothing in openHC talks to it.
- **The IO microcontroller is not a child of its UART.** serdev puts a UART
  child on every port of the PCI function's node, the console included, so the
  `io-mcu` node sits at the root of the tree, and `gpio-ohc-iomcu`'s line
  discipline is attached to `ttyS1` at boot (`S11ohc-iomcu`, `ldattach 29`).
  See [the IO microcontroller](/shared/io-as-gpio/#bound-by-firmware).

Until 2026-12 these were polled `8250_of` ports on the legacy addresses, with
01:0b.0 disabled so the IO microcontroller could be a serdev child of `uart1`;
upstream would not take the polled-TX patch that needed (platform devices for a
PCI device's ports).

## Boot flash

The chip under `bootflash` is the 16 MiB S25FL127S holding CEFDK and the Master
Flash Header, probed by JEDEC id. `spi-max-frequency` is 16.67 MHz, the clock
ratio the driver programs in `ce5xx_hw_init()`.

The partitions are named views of the regions CEFDK's mask ROM fixes, from
`mfh list spi_nor` on an EA1. The whole chip stays `mtd0`
(`MTD_PARTITIONED_MASTER`), so the offsets restore and the flasher write at keep
their meaning. The views are `mtd1`–`mtd3` and **read-only**, so nothing can
erase through one; writes go through `mtd0`.

| Partition | Offset | Contents |
|---|---|---|
| `cefdk` | 0x0 | `cefdk_s1`, `cefdk_s2`, `cefdk_s1h`, `cefdk_s2h`: the firmware itself |
| `mfh` | 0x80000 | The item table (SHA-256 at +0x1e0, checked by the mask ROM) and its chained banks, up to `uc8051_fw` at 0x80800 |
| `mfh-items` | 0x80800 | The items' contents: 8051 firmware, manifest, `ip_params`, `cefdk_params` (with the autoscript enable byte), splash, `plat_params`, openHC's script |

The items' offsets differ per box, so the MFH table is what locates them. See
[boot chain](/ea/boot-chain/) and [the EA-1 page](/ea/ea1/).

## Framebuffer

CEFDK leaves the VDC pipe running 720x480 out of a fixed buffer in an
e820-reserved window, and `simple-framebuffer` takes it over as `/dev/fb0`. The
values were read off the VDC on an EA-3: `upp_c` surface `0x7fc00000`, stride
`0xb80` (736 px × 4 = 2944 bytes). Size is stride × height. `ce5300-drm` takes
it over at boot and sets real modes: [graphics](/ea/graphics/#simpledrm-the-720x480-fallback).

## LEDs and the ID button

The six `gpio-leds` were recovered verbatim from the stock kernel's `gpio_led[]`
(`num_leds = 6`); the two 4-ball LEDs are active low. The full table and how it
was extracted are on the [EA-3 page](/ea/ea3/#the-led-map-recovered-from-the-stock-kernel-binary).
The names are ABI: iod and `OHC_RESTORE_BUTTON_LED` address them under
`/sys/class/leds`.

The front ID button is GPIO 32, **active low** (released reads 1, pressed 0,
verified on an EA1). It triggers `ohc-restore-button`'s long-press
return-to-stock ([recovery](/shared/recovery/)).

- It is `gpio-keys-polled`, as on stock, because `gpio-intelce` has no
  interrupts. The 40 ms poll and 20 ms debounce come from the stock kernel's
  tables.
- The input device's name is ABI: udev links it as `/dev/ohc/input/id-button`
  (`70-openhc-io.rules`).
- Stock sent `KEY_F5`. openHC sends `KEY_RESTART`, the usual code for a reset
  button, which a browser on the display does not read as "reload".

## GPIO hogs and line names

The boot-time states come from stock `/etc/init.d/c4_gpio_config`. Outputs are
hogged high (released from reset, or enabled). A line no file hogs keeps
whatever CEFDK left it at.

**They have to be hogs, not an init script.** By the time userspace runs,
everything the kernel probes at boot has already missed its device. Measured on
an EA3: `gpio26 usb_2_serial_reset` was an output driven low, holding the
USB-serial bridge in reset.

**Where each hog lives.** `ea.dtsi` hogs only the lines every EA board uses
(`setup_gpio_common()`). A line that belongs to a feature (the switch, the DSP,
Wi-Fi) or one model (the EA-5's `usb_3_reset`) is hogged in that feature's or
model's `.dtsi`, so a board without the hardware never drives it.

| Line | GPIO | Hogged in | Notes |
|---|---|---|---|
| `io_reset` | 7 | `ea.dtsi` | IO microcontroller |
| `usb_2_serial_reset` | 26 | `ea.dtsi` | CP2104 in front of the EM357 Zigbee radio |
| `zigbee_reset` | 29 | `ea.dtsi` | EM357 released, so it runs its application from power-on |
| `ldo_enable` | 43 | `ea.dtsi` | |
| `n_fpga_reload` | 57 | `ea.dtsi` | |
| `n_twelve_volt_current_limit` | 75 | `ea.dtsi` | EA1/EA3 power block |
| `n_usb_current_limit` | 121 | `ea.dtsi` | EA1/EA3 power block |
| `gb_eth_reset`, `gb_sw_reset` | 5, 8 | `ea-switch.dtsi` | |
| `codec_reset`, `dsp_reset` | 24, 101 | `ea-adau1451.dtsi` | Boards with an ADAU1451 |
| `usb_3_reset` | 28 | `ea5.dtsi` | |
| `wlan_disable` | 27 | `ea-wifi.dtsi` | High = radio **enabled** |

**The power block.** Stock `setup_gpio_ea1()` and `setup_gpio_ea3()` both drive
75 and 121 high; `setup_gpio_ea3()` adds only `ac_pwr` (80, named in `ea3.dtsi`), and
`c4_board_name()` is "ea1" for the PoE board too. `poe_type` (54) and
`twelve_volt_ok` (122) are the inputs of the same block: named, not hogged.

**`wlan_disable`.** Stock drives it high in `setup_gpio_common()` and `wlan0`
comes up that way, so high is the radio's enabled state despite the name. See
also the [EA-1 page](/ea/ea1/).

**Names.** `gpio-line-names` is one property, so it cannot be split across files
the way the hogs are. `ea-gpio-names.dtsi` names the lines every board has, and
a feature or model line appears as `EA_LINE_<n>`, a macro the feature's or
model's `.dtsi` defines (next to its hog, if it has one). Unset, it falls back
to `""`. That is
why the file is included last, and why a named line means the hardware is there.
Names are stock `c4_gpio_config`'s where it has one; the few that are openHC's
(`usb_rear_power`, `usb_rear_oc`) say so.

Inputs (board-id straps, status and fault flags) are named but never hogged, so
`gpioget`/`gpiofind` can read them. GPIO 32 (`id_button`) is the exception: the
`gpio-keys-polled` node holds it. GPIOs 17–23 are the seven straps the stock
kernel's `id_straps()` reads (revision = bits 0–3, board type = bits 4–6), so
23 is `board_id6`; the stock script's `src_reset` on 23 is commented out. How
names reach userspace: [IO naming](/shared/io-naming/).

## Rear USB power

The rear USB port (EHCI 01:0d.1) is powered through a load switch on GPIO 44.
That line is **not** in the stock script. Stock's closed `c4overcurrent` driver
drives it, registered by `ninjago_board_init()` on every board type with platform
data `{ gpio_oc = 97, gpio_pwr = 44 }`. Its probe drives 44 low, waits, then
high. On a falling edge of 97 (the load switch's active-low fault flag) it cuts
44 for 2500 jiffies and powers it back up.

Measured on an EA3 (PR #51): the bootloader leaves 44 low and the port sees
nothing (PORTSC SE0, no connect). Driven high, a USB stick enumerates as
high-speed; low again, it disconnects.

openHC describes 44 as a `regulator-fixed` that is the controller's
`vbus-supply` (patch 0016), not a hog. It follows root-hub port power, so
usbcore's port control cuts the port's 5 V:

```
echo 1 > /sys/bus/usb/devices/<roothub>-0:1.0/<roothub>-port1/disable
```

or `uhubctl`. That needs the regulator core, which only the fat kernel carries
(`linux/real-kernel.fragment`). The size-limited bootstrap kernel has none, so
on it the rear port stays unpowered; it only has to reach p1 and kexec.

The names `usb_rear_power` and `usb_rear_oc` are openHC's; the vendor's are only
the driver's `gpio_pwr`/`gpio_oc`. Nothing acts on the fault line yet. It is
named so it can be watched.

## Fan and thermal zone

The fan is a mainline `pwm-fan` on `pwm` channel 2, the cooling device of the
`heatsink-thermal` zone, which reads the LM75 at `i2c-0` 0x48. The 100 kHz PWM,
the 30% floor, the trip curve, manual control and the 95 °C critical trip are
all on the [fan page](/ea/fan/).

This replaced the shell daemon `ohc-fand`. The curve is `ohc-fand`'s (the stock
`[ea_fan]` profile with a 30% floor), and sysmond's 80 °C hot trip, which ends a
manual hold, was `ohc-fand`'s CRITICAL. A device tree cannot say "hold for
60 s", so the first trip's 1 °C hysteresis stands in for `ohc-fand`'s cool-down
hold at the floor. The LM75 and fan `label`s ("Heatsink", "Fan") are the hwmon
labels the Health panel shows.

## The GbE fixed link

On boards with the BCM53125 (EA3, EA5, EA1 v2 PoE) the GbE MAC has no PHY:
nothing answers on its MDIO bus, and the MAC talks RGMII straight to the
switch's port 5. `ea-switch.dtsi` says so the standard way. The EA1 without
the switch has a real PHY instead ([below](#the-ea1s-phy-patches-0022-0024)).

```dts
gbe: ethernet@c,0 {
	reg = <0x16000 0 0 0 0>;
	phy-mode = "rgmii";

	fixed-link {
		speed = <1000>;
		full-duplex;
	};
};
```

Mainline `e1000` ignores all of this and fails probe with `-EIO` after
scanning 32 MDIO addresses. Patch `0022` hands the link to phylink instead:

- **Probe** creates a phylink instance from the node when it has a `fixed-link`
  (or, with `0023`, a `phy-handle`), and skips the PHY scan. Only `rgmii*` phy modes are
  accepted. No `pause` in the node means flow control off, which matches the
  switch side (port 5's override, 0x4b, has no pause bits).
- **Link up** (phylink's `mac_link_up`) forces the MAC: CTRL gets
  `SLU|FRCSPD|FRCDPX` with the speed bits and `FD` written explicitly, not
  inherited from CEFDK, CTL_AUX bit 0 is cleared (RGMII), the pause
  thresholds are set, and transmit is enabled. Link down disables transmit.
  A mutex orders these against MAC resets, which put the same values back.
- **Link state** and the carrier are phylink's; e1000's own PHY reads,
  writes and resets are refused. `ethtool`, pause settings, `nway_reset` and
  the MII ioctls go to phylink. The register dump leaves the PHY words zero and
  the offline self-test skips PHY loopback. phylink is started and stopped
  with the interface, across suspend and in PCI error recovery.

phylink gets the device's OF node as its fwnode explicitly, not
`dev_fwnode()`. 01:0c.0 has
no ACPI companion (the DSDT's GbE `_ADR` is the wildcard `0x000CFFFF`, which
Linux never matches; no `firmware_node` in sysfs), so today the two are the
same. If patch 0017 is ever replaced by keeping the bridge's ACPI companion
as the fwnode, `dev->of_node` still points at this node and e1000 keeps
working.

Before phylink, openHC carried `0003`, which parsed the node by hand, and
before that Control4's "internal fake PHY" mode (ported from their GPL drop),
which answered MDIO reads from a canned register table with a made-up
BCM53125 PHY ID and keyed on the CE5300 host bridge's PCI ID.

**CTL_AUX bit 1 does nothing on the CE5300.** The vendor driver ORs `0x2`
into CTL_AUX (`0xE0`) for its fake PHY, and openHC's port copied that. On an
EA3 the register reads `0x100` (endianness field only) even with that code
running. Writing `0x102` by hand reads back `0x100`, while `0x104` reads back
`0x104`, so the register takes writes and bit 1 is simply not there. The link
passed traffic either way. Mainline's RMII path clears the same bit next to
bit 2 ("J/K bits required for receive"), so on the CE4100 it is probably an
RMII receive option. The e1000 patches leave it alone.

Don't poke CTL_AUX's upper bits on a live box: bits 8-11 select descriptor
and packet endianness, and clearing them stopped the MAC until a power cycle.

### Tested on an EA3 with `0003` (2026-11-09, RAM boot)

| | Switch off | Switch on (`ohc.switch=1`) |
|---|---|---|
| Probe | `fixed link, 1000 Mbps full duplex`, no PHY scan | same; b53 attaches, `DSA: tree 0 setup` |
| Link, DHCP | carrier, lease on `eth0` | lease on `br-lan` via `lan2`, SSH through the switch |
| `ethtool eth0` | 1000/full, Port MII, autoneg off, pause off | same |
| TCP throughput, each way | 941 / 941 Mbit/s (2 GiB), 0 errors | 892 in / 940 out (1 GiB) |
| `ethtool -s`, `SIOCGMIIPHY/REG`, `SIOCSMIIREG` | `EOPNOTSUPP` | same |
| `ethtool -t offline` | PASS (PHY loopback skipped) | not run |
| MDIO block (BAR1) | all zero after every test | same |
| CTRL speed/force bits cleared by hand, then down/up | rewritten to `0x00001A49` (1000/full forced) | not run |

With the switch on, eth0 counts a few hundred RX `missed` per GiB received at
line rate, with or without flow control, and none with the switch off: the
Atom falls behind on DSA-tagged frames, the link itself is clean. `lan1` had
nothing plugged in, so lan1-to-lan2 forwarding wasn't exercised; the e1000
side of it is the same conduit.

## The EA1's PHY (patches 0022-0024)

The EA1 v1/v2 has no switch. Its e1000 talks RGMII to a **Realtek RTL8211E**
at MDIO address 1 (ID `0x001cc915`; it also answers at 0, the broadcast
address). Control4's kernel runs these boards in `REAL_PHY` mode (`IS_NYA`).
`ea-gbe-phy.dtsi` describes it:

```dts
&gbe {
	phy-mode = "rgmii-id";
	phy-handle = <&gbe_phy>;

	mdio {
		gbe_phy: ethernet-phy@1 {
			reg = <1>;
			leds { ... };	/* the jack LEDs, see ea/switch */
		};
	};
};
```

`0023` runs it: with a `phy-handle`, e1000 registers its MDIO bus (BAR1
`MDIO_CMD` at `+4`, `MDIO_STS` at `+0`) from the `mdio` node, so the Realtek
driver probes the PHY, and phylink connects it when the interface opens. The
MAC follows the speed and duplex it negotiates. The Realtek driver brings the
RTL8211E's LEDs as netdev-trigger LEDs. The MAC has no LPI support, and phylink
only disables EEE in a PHY for MACs with LPI operations, so `0024` gives e1000
empty ones.

**Jack LEDs.** Green is the PHY's LED0, yellow its LED1; LED2 isn't wired.
Found on an EA1 by rewriting the LED registers (extension page `0x2c`, `0x1c`
link bits and `0x1a` activity bits) and watching the jack. The PHY's defaults
(`0x1c` = `0x9770`, `0x1a` = `0x00d1`) already make LED0 activity and LED1
link. Yellow still blinked, because the RTL8211E's **EEE LED mode** blinks the
link LED about once a second while the line idles in low-power mode, and EEE
was negotiated with the switch. With EEE advertisement off (MMD 7.60 = 0,
renegotiated), yellow was solid and green flickered with traffic.
`S42port-leds` sets yellow to `link` and green to `link rx tx` through the
netdev trigger, so green is on with a link and blinks off with traffic, as on
the HC-250.

phylink, phylib and the Realtek driver are built into both kernels
(`common.fragment`): the bootstrap kernel needs them for its network too.

Before this, the shared `ce5300.dtsi` gave every EA the fixed link, so the
EA1's MAC was forced to 1000/full while the PHY negotiated on its own.

**The PHY adds both RGMII delays: `phy-mode = "rgmii-id"`.** The RTL8211E's
delay register (extension page `0xa4`, register `0x1c`) reads `0x8577` with the
straps in charge (force bit 13 clear), and its delay bits 12/11 read clear even
though the straps turn the delays on. Measured on an EA1 under the fixed-link
kernel (2026-11-16), each setting forced by hand for 10 s with a ping to the
gateway, then put back:

| Bits 13/12/11 | phy-mode the Realtek driver writes it for | Ping |
|---|---|---|
| `0x2000` | `rgmii` | 0 of 10 |
| `0x2800` | `rgmii-rxid` | 0 of 6 |
| `0x3000` | `rgmii-txid` | 0 of 6 |
| `0x3800` | `rgmii-id` | 6 of 6 |
| straps (`0x8577`) | none | works |

### Tested with phylink (2026-11-16, RAM boots of the CI images)

| | EA1 (RTL8211E, `phy-handle`) | EA3 (`fixed-link`, `ohc.switch=1`) |
|---|---|---|
| Probe | `PHY [0000:01:0c.0:01] driver [RTL8211E Gigabit Ethernet]`, `phy/rgmii-id` | `fixed/rgmii`; b53 attaches, `DSA: tree 0 setup` |
| Link | 1000/full, flow control rx/tx | 1000/full, flow control off |
| TCP, each way | 941 / 939 Mbit/s (512 MiB), 0 errors | 900 out / 930 in through `lan2`, 0 errors |
| 100M | 10/100 advertised: renegotiated to 100/full, MAC followed, 95.1 Mbit/s; back to 1G | not applicable |
| EEE | MMD 7.60 = 0 (partner advertises 0x0006) | no PHY |
| Jack LEDs | offloaded, match the HC-250 (seen at the jack) | b53 LEDs are #182 |
| Other jack / STP | single jack | cable moved to `lan1`: listening, learning, forwarding, 942 Mbit/s |
| MTU change (reinit) | 1500 → 1496 → 1500: speed kept, stats counting, 949 Mbit/s | 1504 → 1508 → 1504: link held, TX back, 947 Mbit/s |
| `ip link` down/up | relinks in 6 s, LEDs still offloaded | not run (DSA conduit) |

Rerun after the pre-send review (CI image 531dbdb), with the same results for
the rows above. Not exercised: suspend/resume, PCI error recovery and a
TX-timeout reset.

## The switch

`ea-switch.dtsi` puts the BCM53125 on SSP chip-select 1 with its CPU port, for
the EA3s, the EA-5s and the `ea1-v2-poe`. Each of those declares its own user
ports under `&switch_ports`: `lan1` and `lan2` on the EA3 and ea1-v2-poe, `lan0`
to `lan4` on the EA-5. The port map and the evidence for it are on the
[switch page](/ea/switch/). What the node itself rests on, all measured on a
live EA3:

- **SPI mode 3 at 1843200 Hz**, from Control4's own
  `b53SpiInit()`/`spiMasterConfig()`: SPH=1, SPO=1, `clock_div` 1 = the SSP's
  3686400 / 2. In mode 0 transfers complete but the switch never answers. That
  cost the most time.
- **Port 5 is the CPU port, not the IMP port 8.** Link summary 0x24 (ports 2
  and 5), their MIB counters mirror each other, and port 5's GMII override reads
  0x4b (forced 1000/full), the other end of the GbE fixed link. Port 2 is the
  primary jack; port 1 is the second jack, isolated in the stock config.
- **The CPU port has no `phy-mode`/`fixed-link` on purpose.** b53 is on DSA's
  `dsa_switches_apply_workarounds` list, so DSA logs that and skips phylink for
  the port, leaving firmware's forced link alone, as the old platform data did.
  Add a `fixed-link` only after proving b53's port-5 reconfiguration keeps the
  link.
- **The node is always present.** Whether b53 binds is `S39ea-switch`'s call: it
  loads `b53_spi` only with `ohc.switch=1`, because a half-attached switch takes
  the SoC MAC with it.

The EA-5's extra ports (0, 3, 4) are added in `ea5.dts`; which jack is which is
unverified.

## IO microcontroller

The IO microcontroller (TI Tiva TM4C1231D5) is a serdev child of `uart1` at
460800 baud, bound by `gpio-ohc-iomcu`. Each model's `.dtsi` lists its jacks,
relays and contacts. The protocol and per-board details are on the
[IO-MCU page](/shared/io-mcu/).
