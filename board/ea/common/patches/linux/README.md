# EA-family kernel patches (Buildroot `BR2_GLOBAL_PATCH_DIR`)

Applied to vanilla Linux 7.3.3 for every `ea*` board, after the x86 patches
the EA family shares with the HC-800 in `board/common/patches/linux/`
(today one: **0015**, the built-in device tree). Both directories are in
`BR2_GLOBAL_PATCH_DIR` (`common_defconfig`).

There are three kinds of EA kernel source, and each has one home:

| Where | What belongs there |
|---|---|
| `board/ea/common/kernel/arch/x86/boot/dts/` + `board/ea/<model>/<model>.dtsi` + `board/ea/<model>/<board>/<board>.dts` | **board description** — which device sits where (shared `.dtsi` + the board's `.dts`) |
| `board/ea/common/kernel/drivers/`, `sound/` | new drivers for the SoC's own PCI functions (a copy) |
| `board/ea/common/patches/linux/` | edits to existing upstream files (a diff) |

The first two are copied into the kernel tree by `OHC_KERNEL_MIRROR_HOOK`
(`board/external.mk`) and registered through `kernel/objs.mk`. Copies beat
patches whenever a file is new: the source stays a normal file you can edit,
grep and compile-check, with no diff context to go stale on a kernel bump.

## The short version

| # | Patch | Why it must stay a patch |
|---|---|---|
| 0001 | i2c-pxa CE5300 | 4th controller (the codec's bus); BAR-indexed DT nodes; CE4100 compatible; optional clock |
| 0009 | spi-pxa2xx CE5X00 | the CE5300's SSP shares the CE4100's PCI id but is Quark X1000's SSP (layout and DDS clock) with the CE4100's chip select in SSSR, and its CS drops whenever the TX FIFO runs dry, so multi-transfer messages are merged and a transfer that fits the FIFO is queued with the clock stopped |
| 0007 | ASoC CE5300 | **not applied** (`.disabled`) — WIP, see below |
| 0015 | x86 built-in DTB | x86 has no way to carry its own device tree; adds `BUILTIN_DTB`. **Shared**: lives in `board/common/patches/linux/` |
| 0016 | ehci-pci VBUS supply | rear-USB power (gpio44) follows root-hub port power, so the port is switchable from Linux |
| 0017 | PCI bridge keeps its ACPI companion | the A/V bridge 00:01.0 needs a DT node (bus 1 inherits it), which used to cost it its ACPI companion and so every bus-1 device its IRQ (the _PRT lives there); a bridge with a DT node now gets its companion too, with the node kept as of_node only, as `device_add_of_node()` does |
| 0019 | b53 CPU mirror to port 5 | with port 5 as the only CPU port, b53's dual-IMP mode sends CPU-bound frames (BPDUs, snooping copies, standalone traffic) to the unwired IMP port 8; mirror them to port 5: the bridge group address on user-port ingress, everything else on port 8 egress (WAN-port select would stop lan1↔lan2 forwarding) |
| 0020 | simple-card `link-name` | name a link's PCM from the DT (`simple-audio-card,link-name` or `link-name` on a dai-link) instead of `<cpu dai>-<codec dai>`, so the EA3's PCMs are `Analog`, `Coax` and `Coax in`; also stops passing the name as a format string |
| 0021 | b53 LEDs | the BCM53125 drives the jack LEDs from its own LED controller, which mainline b53 leaves at strap defaults; registers the DT `leds` of each user port as netdev-trigger LEDs offloaded to it (upstream candidate, net-next) |
| 0022 | e1000 CE4100 phylink fixed link | with a `fixed-link` (switch boards) phylink owns the link and the MAC is forced to what it resolves; mainline e1000 otherwise fails probe there (no PHY on the MDIO bus). Replaced 0003, the hand-rolled fixed link |
| 0023 | e1000 CE4100 PHY via phylink | with a `phy-handle` (the EA1's RTL8211E) the GbE's own MDIO bus is registered from the `mdio` node and phylink connects the PHY (RGMII delays, netdev-trigger LEDs) |
| 0024 | e1000 CE4100 no EEE | the MAC has no LPI; empty LPI ops make phylink disable EEE, whose LED mode blinks the RTL8211E's link LED at idle. 0022-0024: upstream candidates (iwl-next), no change without the DT properties; E1000 selects PHYLINK |
| 0025–0029 | mcp4018: AD5246 + `read_avail` + vdd; its binding; generic `out_resistanceY_raw_available` ABI | the EA-3 v2's fan speed is an AD5246, which needs an IIO channel for iio-fan (the `iio-fan` submodule). Upstream-ready series for iio.git, not sent yet |
| 0030 | iosf_mbi CE5300 PCI ID | the CE5300 host bridge (`8086:0c40`) has the standard IOSF mailbox; `ce5300-drm` reaches the display PLL and HDMI PHY through `iosf_mbi` instead of its own copy (upstream candidate, x86/platform) |
| 0031 | ASoC sigmadsp `name_prefix` | `sigmadsp_alloc_control()` calls `snd_soc_cnew(..., component->name_prefix)` so dual-DSP cards (EA-5 `Zone 1`/`Zone 2` ADAU1451s) do not collide with `-EBUSY` on duplicate control names (upstream candidate, asoc) |
| 0032 | PCI quirk: CE5300 SATA to AHCI | CEFDK `bootlinux` leaves the EA-5's SATA (`00:0e.0`) in IDE mode (`8086:0c80`); an early fixup tries MAP[7:6] = 01b and verifies `0x0c82` readback (restoring `0x90` and warning if the SoC still needs an earlier AHCI strap). Only built with `CONFIG_ATA` (EA-5) |
| 0033 | ahci: CE5300 `0c82` | adds `8086:0c82` to `ahci_pci_tbl` and fills an empty `PORTS_IMPL` from CAP.NP (libahci only does that below AHCI 1.3; stock forces `0x3`). For the EA-5's rear eSATA, with `CONFIG_SATA_AHCI=m` (`ea5/linux.fragment`) |

Retired: **0012** (GEN3 FCR/FIFO — not needed, tested live; see below).
Retired by mainline `8250_pci`: **0010** (polled TX from the LSR; upstream
declined it, 2026-12), **0006** (force the GEN3 UARTs to XScale), **0011** (keep
8250_pci off the 0x2e66 UART) and **0002** (legacy-table BASE_BAUD). The UARTs
are `8250_pci`'s CE4100 entry now, with their interrupt and the right clock; see
docs ea/device-tree, UARTs.

New-file drivers in `board/ea/common/kernel/drivers/`:

| Driver | Lands at | Registered as |
|---|---|---|
| `gpio/gpio-intelce.c` | `drivers/gpio/` | `obj-y` |
| `pwm/pwm-ce5300.c` | `drivers/pwm/` | `obj-y` |
| `spi/spi-ea-ce5xx.c` | `drivers/spi/` | `obj-y` |

---

## The board device tree

CEFDK's `bootlinux` hands the kernel no DTB, so for a long time everything ACPI
does not describe was board description written in C: `leds-ea-board.c`,
`gpio-ea-board.c`, `spi-ea-b53-board.c`, `ce5300-ea-board.c` and `ce5300-fb.c`.
They are gone. Each board's tree is now linked into the kernel:

* **0015** adds `CONFIG_BUILTIN_DTB` / `CONFIG_BUILTIN_DTB_NAME` to x86 (the
  pair loongarch has, on top of `GENERIC_BUILTIN_DTB`), and
  `x86_flattree_get_config()` uses it when no `SETUP_DTB` came from the boot
  loader. `common.fragment` turns it on; each board's fragment names its tree.
* **ACPI keeps the platform.** x86 only takes SMP/IRQ config from a tree when
  `acpi_disabled`, so CPUs, interrupts and PCI routing stay ACPI's. The tree
  only hangs board devices off PCI functions. A wrong tree loses those devices;
  it does not lose the boot.
* **Matching.** `pcibios_get_phb_of_node()` finds the root bus node by
  `device_type = "pci"` + `bus-range`; `pci_set_of_node()` finds each device by
  the devfn in `reg`. The layout follows `arch/x86/platform/ce4100/falconfalls.dts`.
  A described PCI device gets an OF fwnode *instead of* its ACPI companion
  (`pci_set_acpi_fwnode()` skips devices that already have one). None of the
  drivers involved use ACPI.
* **Iterating without a rebuild.** A DTB from the boot loader wins over the
  built-in one, and kexec-tools passes one on x86:
  `kexec -l bzImage --dtb=test.dtb --command-line="$(cat /proc/cmdline)"`.
  `/sys/firmware/fdt` holds the tree the running kernel used.

| File | Describes |
|---|---|
| `ce5300.dtsi` | the PCI functions used (audio, GPIO, 4×I2C, SSP, GbE) + `i2cN` aliases |
| `ea.dtsi` | every EA: LEDs, common reset/enable hogs (IO-MCU, Zigbee, USB-serial, LDO, FPGA), rear-USB VBUS (gpio44 regulator-fixed, PR #51) as the EHCI vbus-supply, LM75, CEFDK framebuffer |
| `ea3.dtsi` | EA3 GPIO block (`setup_gpio_ea3()`) |
| `ea-wifi.dtsi` | the `wifi` feature: `wlan_disable` |
| `ea-switch.dtsi` | the `switch` feature: BCM53125 on SSP CS1 + `gb_sw_reset`/`gb_eth_reset` |
| `ea-audio-dsp.dtsi` | the `audio-dsp` feature: ADAU1451 on i2c-3 with its firmware and program check, the simple-audio-card, `codec_reset`/`dsp_reset` |
| `ea-gpio-names.dtsi` | `gpio-line-names`, included last; feature lines are named only when the feature is included |
| `board/ea/<model>/<board>/<board>.dts` | the board: includes matching its `ohc.features` (checked by `build.sh`) |

A GPIO line is hogged by the file for the hardware it serves, so a board without
that hardware never drives it; an unhogged line keeps whatever CEFDK left it at.

What the move changed, beyond deleting C:

* **GPIO lines have names now** (`gpio-line-names`), so `gpiofind dsp_reset`
  works. The old file only set consumer labels, which no by-name tool sees.
  Inputs (board-id straps, the ID button) are named but not claimed.
* **Each line is driven only where its hardware is.** `gpio-ea-board.c` drove
  every line on every board, including the EA3 block (75, 121) on EA1s. Now the
  DSP/codec resets come with `audio-dsp`, the switch/GbE resets with `switch`,
  `wlan_disable` with `wifi`.
* **The switch gate moved.** `ohc.switch=1` was read by the C file that
  registered the switch. The device now always exists, and `S39ea-switch`
  decides whether `b53_spi` loads — same flag, same default (off).
* **The SoC UARTs are PCI ports.** `8250_pci` drives 01:0b.0 (0x2e66) with its
  IRQ; `reserve=` keeps the legacy 0x3f8/0x2f8 probes out of slots 0 and 1, so
  BAR0/BAR1 are ttyS0/ttyS1. The IO-MCU is a line discipline on ttyS1, not a
  serdev child (serdev would put it on every port of the function).
* **0012 (GEN3 FCR with DMA_SELECT, 64-byte FIFO) is retired.** Tested live on an
  EA3: with ttyS1's FCR rewritten to mainline XScale's 0x81 (and to 0x01) through
  /dev/port, relay reads (10/10) and 99-pulse IR sends (10/10, frames of several
  FIFO-loads) were all answered by the IO-MCU. DMA_SELECT made no difference;
  mainline's 32-byte tx_loadsz is below the hardware FIFO, so it cannot hurt.
* **The switch is described the supported way.** DSA's platform_data path is
  legacy and silently needs `dsa_chip_data.netdev[cpu_port]`; the OF path
  resolves the conduit from `ethernet = <&gbe>`. The CPU port carries no
  `phy-mode`/`fixed-link` on purpose: b53 is on DSA's workaround list, so DSA
  skips phylink for it and leaves firmware's forced 1G link alone, exactly as
  before.

---

## Per-patch detail

### 0001 — `i2c-pxa`: four controllers, DT nodes, optional clock

**Necessary as a patch: yes.** It edits two upstream files.

* **`CE4100_PCI_I2C_DEVS` 3 → 4.** The CE5300 has FOUR I2C controllers, not the
  CE4100's three. The fourth BAR sits at `0xdffe0e00`, discontiguous from the
  other three (`0xdffe0500/0600/0700`), which is why it went unnoticed for so
  long. Measured on a live EA3: BAR3's registers at `+0x14`/`+0x18` read
  `0x03`/`0x12`, byte-identical to the three working controllers. That fourth bus
  is where the **ADAU1451 audio codec (0x38)** lives — Control4's own ASoC device
  name `"adau1451.3-0038"` says bus 3. **Audio cannot work without this line.**
* **Child nodes are matched by BAR index** (`reg = <bar>`), not by translated BAR
  address as upstream did: with `pci=realloc` a BAR can move, its index cannot.
  A BAR with no node still registers, bare, so a device-tree mistake never takes
  the box's i2c — and with it the LM75 the fan is driven from — away.
  (`ohc-ea-hw` still instantiates the LM75 by hand if `0-0048` is missing; that
  one has no thermal zone, so the fan stays at the full speed pwm-fan probes at.)
* **`"intel,ce4100-i2c"` compatible in i2c-pxa.** Upstream's CE4100 DT path has
  rotted: a DT-probed adapter matched no compatible and fell back to
  `REGS_PXA2XX`, the wrong register offsets.
* **`devm_clk_get_optional()`.** With `CONFIG_COMMON_CLK=y` (needed for
  `spi-pxa2xx-pci`) a required clock is a real lookup, and this SoC has no clock
  provider, so every adapter failed with
  `pxa2xx-i2c ce4100-i2c.0: error -ENOENT: failed to get the clk`. The rate is
  only read under `high_mode`, so the clock is optional; this replaces the
  placeholder fixed-rate clock the old patch registered per adapter.

### 0015 — x86: built-in device tree

**Necessary as a patch: yes** — it adds Kconfig symbols and an early-boot hook
to `arch/x86`, plus the `arch/x86/boot/dts/Makefile` every other DT
architecture has. See "The board device tree" above. It lives in
`board/common/patches/linux/` because the HC-800 links its tree the same
way; there is one copy.


### 0016 — ehci-pci: board VBUS supply follows root-hub port power

**Necessary as a patch: yes** — it adds a `.port_power` hook to ehci-pci.
The rear USB port's 5 V is a load switch on gpio44 that the controller knows
nothing about (stock drove it high from a closed board driver; PR #51 found it).
The board DTB makes it a `regulator-fixed` and the controller's `vbus-supply`;
the hook switches it from root-hub port power, the way chipidea drives its VBUS
regulator, so the port's `disable` attribute and uhubctl really cut VBUS. The
root hub has to advertise per-port power switching for usbcore to send
PORT_POWER at all, so the patch sets `HCS_PPC` in the cached `hcs_params` when a
supply is present (single-port controllers only). The regulator core is only in
the fat kernel (`linux/real-kernel.fragment`); the bootstrap kernel has none and
leaves the rear port unpowered.

### 0022-0024 — e1000 on the CE4100 GbE through phylink

Modify `drivers/net/ethernet/intel/e1000/`. Mainline claims `8086:2e6e` as
`e1000_ce4100` and drives its PHY itself: it scans 32 MDIO addresses, and on
the switch boards (the MAC wired over RGMII straight to the BCM53125's port 5)
it finds none and fails probe with a bare `-EIO`.

`0022` registers the GbE's MDIO bus from an `mdio` DT node. `0023` hands the
link to phylink when the `gbe` node has a `fixed-link` (switch boards,
`ea-switch.dtsi`) or a `phy-handle` (EA1, `ea-gbe-phy.dtsi`): the MAC is forced
to the speed/duplex/pause phylink resolves, and ethtool and the MII ioctls go
to phylink. `0024` turns EEE off on the PHY. Boards without the properties are
unchanged. Details and test results are on the
[device tree page](/ea/device-tree/#the-gbe-fixed-link).

They replaced `0003`, which parsed `fixed-link` by hand, and before it
Control4/Intel's "internal fake PHY" port (canned MDIO register table, a
made-up BCM53125 PHY ID, a check for host bridge `8086:0c40`).

### 0007 — ASoC CE5300 AUD_IO (**disabled**)

Not applied: the filename ends in `.disabled`. Skeleton for the one piece of the
EA audio path missing from Control4's GPL drop (the PCM/DMA platform component).

Deliberately probe-only: it maps BAR0 and logs, but does **not** register an
ASoC component, because a PCM device whose trigger cannot move samples is worse
than no sound card at all. Register map in `https://the1truejoe.github.io/openHC/ea/audio-regmap/`.

*Could be an out-of-tree module* once it does something.

---

### 0014 — EHCI CE5300/CE2600 host-controller bring-up

The EA's three USB controllers (PCI 192e:0101, a TransDimension/TDI core, rev 07)
all die at probe with `can't setup: -110` — ehci_setup()'s reset handshake times
out — so there is no USB at all. The silicon is fine (registers read back sanely;
a hand-poked HCRESET completes). The core is an OTG part with Moorestown-style
per-port HOSTPC registers, and until `ehci->has_hostpc` is set the driver uses the
wrong register path and the controller never enters host mode. Patch folds Intel's
GPL `CONFIG_GEN3_USB` quirk (has_hostpc for device 0x0101 rev >= 6, plus
`has_tdi_phy_lpm = 0` for its LPM-less PHY) into the existing `PCI_VENDOR_ID_TDI`
case. has_hostpc also fixes PORTSC line-status decoding, which is what lets a
full-speed device — the EM357 Zigbee module's CP2104 on 01:0d.2 — enumerate. Needs
`CONFIG_USB_EHCI_ROOT_HUB_TT` (common.fragment) because has_tt=1 and there is no
companion controller.

Carried as the two patches sent to linux-usb as v2 (2026-10-27): `0014-…-1`
skips ehci-pci's SBRN and port-wake config reads (0x60-0x62 shadow a BAR on this
core, so SBRN read 0, the controller reported USB 0.0 and `ehci_shutdown()`
returned early), and `0014-…-2` sets has_hostpc and reads host mode back from
USBMODE_EX, because USBMODE reads 0 here and `ehci_halt()` would otherwise skip
stopping the controller. v1 had only the has_hostpc half. Drop both once they
land upstream.

---

## Per-driver notes — `board/ea/common/kernel/drivers/`

These are plain `.c` files copied into the kernel tree by
`OHC_KERNEL_MIRROR_HOOK` and registered through `kernel/objs.mk`. Each binds one
of the SoC's PCI functions by ID; none of them describes the board.

### `gpio/gpio-intelce.c`

**Necessary as a patch: mostly no**, with one caveat. New standalone driver:
128 lines across 4 banks × 32, reconstructed from Control4's GPL drop.

The caveat is that mainline's `gpio-sodaville` binds the **same** PCI ID
(`8086:2e67`) with the wrong CE4100 layout (12 lines instead of 128), so it must
be disabled — `# CONFIG_GPIO_SODAVILLE is not set` lives in
`board/ea/common/linux/common.fragment`. An out-of-tree module would still work,
but only if that config stays set, so the two are coupled.

Confirmed: `intelce-gpio 0000:01:0b.1: CE5300 GPIO: 128 lines on BAR0`.

Note the 7.3.3 API detail: `gpio_chip.set` returns `int`, not `void`.

### `pwm/pwm-ce5300.c`

**Necessary as a patch: no.** Entirely new driver binding PCI `8086:089f` for
the fan. Touches only `drivers/pwm/{Kconfig,Makefile}` plus its own new file.
No upstream driver exists.

*Could be an out-of-tree module.* It is a patch mainly so `CONFIG_PWM_CE5300=y`
works like any other kernel symbol.

### Switch bring-up traps (now `ea-switch.dtsi`)

The switch burned the most time of anything here, so the traps stay recorded:

1. **`CONFIG_SPI_PXA2XX_PCI` cannot be set directly.** It is
   `def_tristate SPI_PXA2XX && PCI && COMMON_CLK` — a *derived* symbol, so a
   fragment assignment is silently dropped. `COMMON_CLK` is the term that was
   missing; without it the PCI glue is never compiled and `01:0b.4` sits
   unbound with an empty `/sys/class/spi_master`.
2. **SPI mode 3, not 0.** Mode 0 transfers complete and the controller's IRQ
   counts up, but the switch never answers and b53 probes `-EINVAL` — which
   looks exactly like a wrong chip select. The vendor's `spiMasterConfig()` sets
   SPH=1 + SPO=1.
3. **The b53 config symbols are `CONFIG_B53` and `CONFIG_B53_SPI_DRIVER`** —
   *not* `CONFIG_NET_DSA_B53*`, which do not exist and which kconfig discards
   without a word.
4. (Platform-data era, kept for history.) The SPI bus number is the SSP's devfn
   (`spi92`), and DSA's platform_data needed `netdev[cpu_port]` set by hand.
   Neither matters with a device tree: the switch is a child of the SSP node and
   the conduit is `ethernet = <&gbe>`.
5. **The CE5300 SSP is Quark X1000's SSP, clock included** (0009). `+0x28` is
   Quark's `DDS_RATE` (100 MHz × DDS / 2²⁴ / (SCR+1), measured), and with it at 0
   the SSP doesn't shift at all. It must be `pxa25x_ssp_comp()`: otherwise
   spi-pxa2xx writes PXA27x's SSTO, at the same `+0x28`, over the clock. That
   was the "wedged SSP" (`SSSR = 0x1F14`) on every kexec boot. It must be in
   `write_SSSR_CS()` too, or every status clear resets the chip select to 0.
   CEFDK leaves stale words in the TX FIFO, so probe clocks them out once.
   An earlier note here said the CE5300 "has no DDS". That was wrong: the SSTO
   writes were clobbering it.
6. **The chip select drops between transfers** (0009). It is the SSP's frame
   signal, released whenever the FIFO runs dry. The pads are dedicated (not in
   the CE5300 GPIO mux), so `cs-gpios` isn't possible. spi-pxa2xx instead merges
   a CE5X00 message of compatible transfers into one bounce-buffered transfer.
   Without that, b53_spi's write-then-read gets 0xff.
7. **…and inside a transfer if the FIFO runs dry** (0009). The IRQ handler's
   word-at-a-time fill (two ~0.7 µs status reads per word) only usually beats a
   4.4 µs byte, and about 1 in 2,500 reads came back with trailing 0xff. Even
   back-to-back posted SSDR writes stall up to 45 µs about once in 100,000
   fills. So a transfer that fits the 32-entry FIFO is queued with the DDS clock
   stopped, and the clock starts once every word is in.

Port map (measured, see `ea-switch.dtsi`): CPU = port 5, jacks = ports 1 and
2, and port 1 is isolated in the stock configuration.

---

## Rules of thumb

* **Changing an upstream file → patch.** You cannot express an edit as a copy.
* **Saying which device sits where → the device tree**, never a C board file.
* **Adding a new driver → `board/ea/common/kernel/drivers/` + a line in `objs.mk`.**
  No diff context to rot, and the source stays greppable and editable.
* **Do not invent a CONFIG symbol.** A copied-in driver has no Kconfig hunk, so
  `obj-$(CONFIG_MY_DRIVER)` expands to nothing and the driver silently is not
  built. Use plain `obj-y`, or gate it behind a real upstream symbol.
* **Check how a symbol is DEFINED before putting it in a fragment.** Assignments
  to `def_tristate`/`select`-only symbols, and to symbols that do not exist at
  all, are discarded in silence. Four separate bugs in the switch bring-up were
  this one mistake wearing different hats:
  `CONFIG_SPI_PXA2XX_PCI` (derived), `CONFIG_NET_DSA_B53*` (never existed),
  `CONFIG_PWM_CE5300` (existed only in a patch hunk that was later deleted),
  and `COMMON_CLK` missing (which silently disabled the SPI glue *and* broke i2c).
