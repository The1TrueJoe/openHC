---
title: HC-800
description: A live pull off an HC-800 rev 4 — the outlier of the lineup, and the cheapest board here to bring up.
sidebar:
  order: 1
  label: Overview & recon
---

Everything below came off a running **HC-800 (board revision 4)** over SSH as
root.

The HC-800 is the odd one out in this tree, in the direction that helps. **It's
not an embedded SoC board at all — it's a small x86 PC.** Lite-On motherboard,
AMI BIOS, Intel Atom D525 + NM10, SATA SSD, GRUB 0.97, with the Control4
peripherals hung off ISA-range 8250 UARTs and the ICH GPIO block. Every part of
the boot chain is stock PC, nothing is signed, and the bootloader reads a plain
text config off an ext3 partition we can already mount over SSH.

## Identity

```
/proc/c4board/name          hc800
/proc/c4board/revision      4
/proc/c4board/type          0   (binary 000)
hostname                    Main-HC800-000FFF57B978
uname                       Linux 3.16.38-8.260.24 #8.260.24-hc800.2 SMP PREEMPT i686
toolchain (/proc/version)   gcc 4.8.3 — "Control4 Toolchain for Intel CE5300
                            Series", the EA toolchain, reused
eth0 MAC                    00:0f:ff:57:b9:78
wlan0 MAC                   44:6d:57:10:c7:aa   (from the radio's EFUSE)
```

DMI, which no other board in this tree has at all:

```
sys_vendor       Lite-On Tech.
product_name     HC800          product_version  X01
board_vendor     Lite-On Tech.  board_name       AE100
bios_vendor      American Megatrends Inc.
bios_version     0.00.17        bios_date        12/20/2011
```

**No codename.** The EA boards are `ninjago`/`garmadon`, the IOX is `hammer`, the
CA-1 is `emmet`; the HC-800 is just `hc800` everywhere, in `/proc/c4board`, in
the filesystem labels, in the kernel version string, and in `.flash.config`. The
Lego naming convention starts after this generation. (The hardware matrix
previously listed `sherman`; nothing on a live unit uses that name.)

### `type` is 0, and the revision comes from GPIO straps

The vendor's `/etc/init.d/gpio` exports three ICH GPIO lines named `board_id0..2`,
and they read:

```
board_id2 = 1   board_id1 = 0   board_id0 = 0     ->  100b = 4
```

which is exactly `/proc/c4board/revision`. So on this board the three straps carry
the **revision**, not a board-type selector — unlike the EA family, where a single
strap voltage into the IO-MCU's ADC picks the board type.

## The machine

```
Intel Atom D525 @ 1.80GHz (Pineview), family 6 model 28 stepping 10
2 cores / 4 threads, 512 KB L2
MemTotal 2060912 kB (2 GB)
```

Chipset:

```
00:00.0 8086:a000   Pineview host bridge
00:02.0 8086:a001   GMA 3150 (IGD)
00:1b.0 8086:27d8   ICH7 HD Audio
00:1d.7 8086:27cc   ICH7 EHCI (+ four UHCI companions)
00:1f.0 8086:27bc   NM10 / ICH7 LPC
00:1f.2 8086:27c1   ICH7 SATA, AHCI mode
00:1f.3 8086:27da   ICH7 SMBus (i801)
02:00.0 10ec:8168   Realtek RTL8111/8168 GbE
```

Everything on that list is ordinary, decade-old, first-class mainline hardware.
There is no custom silicon anywhere in the chipset, the Control4-specific parts
are all hung off the LPC UARTs, the SMBus and the ICH GPIO block.

### The CPU is 64-bit and the vendor did not use it

`/proc/cpuinfo` includes **`lm`** and `nx`. The vendor nevertheless ships a
**32-bit, non-PAE** kernel:

```
Notice: NX (Execute Disable) protection cannot be enabled: non-PAE kernel!
CONFIG_HIGHMEM4G=y
1149MB HIGHMEM available.   887MB LOWMEM available.
```

so their 2 GB is split across a highmem boundary and NX is off. **openHC builds
this board x86_64.** It is the only board in the tree where we deliberately don't
match the vendor's architecture, and the `lm` flag is the whole justification.

## Storage and the partition layout

```
ATA SanDisk SSD U100 8GB on ata1 (AHCI, SATA 3.0 Gbps)
sda   7824600 blocks (7.46 GiB)
```

`ahci` reports two ports populated: `ata1` is the internal SSD, `ata2` is the rear
**eSATA** jack.

| Part | Size | FS | Role |
|---|---|---|---|
| `sda1` | 10.3 MB | ext3 | **GRUB 0.97** — `stage1`, `stage2`, `menu.lst`, `device.map`. 5.3 MB free. |
| `sda2` | 1.0 GB | ext3 | `restore_fs_hc800` — the factory-restore root, with its own `/boot/bzImage`. |
| `sda3` | 200 MB | ext3 | **kernel-only** partition for the main image. 165 MB free. |
| `sda4` | 6.4 GB | ext4 | `root_fs_hc800` — the running vendor root. |

The reason for the odd `sda3` is worth stating, because it's also why our install
is easy: **GRUB 0.97 can't read ext4 extents**, so the kernel can't live on the
ext4 root. Control4 solved that by giving the kernel its own small ext3 partition
— which has 165 MB free and which GRUB can read every byte of.

## Boot chain: AMI BIOS → GRUB 0.97 → bzImage

`/boot/grub/menu.lst` on `sda1`, verbatim:

```
serial --unit=0 --speed=115200 --word=8 --parity=no --stop=1
terminal serial

support_factorydefault	1
factorydefault		0
default			1
fallback		1
timeout			0
hiddenmenu

title		HC-800 Factory Default Image
root		(hd0,1)
kernel		/boot/bzImage root=restore_fs_hc800 type=ext3 ro console=ttyS0,115200 quiet

title		HC-800 Image
root		(hd0,2)
kernel		/boot/bzImage root=root_fs_hc800 type=ext4 ro console=ttyS0,115200 quiet consoleblank=0 vt.cur_default=1
```

Points that matter for the port:

- **Nothing is verified.** No secure boot, no signed kernel, no measured boot, no
  container format. GRUB `kernel` loads a bare bzImage. This is the least
  locked-down boot chain of any board in this repository.
- **`initrd` works.** Confirmed by string-dumping the installed `stage2`: it's
  GNU GRUB 0.97 and carries the `initrd FILE [ARG ...]` builtin and the
  `[Linux-initrd @ 0x%x, 0x%x bytes]` loader message. So an external
  `rootfs.cpio.gz` boots here, with **none of the ~7 MB copy-window ceiling** that
  constrains the EA image.
- **The console is already serial**, at the same 115200 as every other board, and
  GRUB itself talks to it.
- **`timeout 0` + `hiddenmenu`** means no menu is shown. To select a different
  entry, edit `default`. But the menu is NOT unreachable: `terminal serial`
  makes GRUB read keys from `ttyS0` alone (a USB keyboard does nothing), and
  it checks for ESC once, about 7 s after the BIOS prints `2038MB OK`.
  `serial --unit=0` resets the UART FIFO just before that check, so the ESC has
  to arrive within a few milliseconds of it. Sending ESC every ~5 ms from
  `2038MB OK` opens the menu every time ("GNU GRUB 0.97 … Control4 specific
  edition"), and `ESC [ B` + Enter picks an entry. That is how a unit stuck
  booting entry 0 on every boot was brought back without opening it. ESCs
  spaced 80–600 ms apart never land. Use ONE USB-serial adapter at a time: two
  clone FT232Rs reporting the same serial number made macOS's driver stall
  and replay stale data.
- **Adding a third entry doesn't disturb the first two.** The factory-restore
  path stays byte-identical, so recovery is untouched.
- **Back to stock from openHC:** `ohc-flash restore` and the web UI's *Reset
  to stock* both run the box's `restore stock`, which arms Control4's
  factory restore for exactly one boot. The ID button held at power-on is
  still Control4's own factory reset. See [recovery](/shared/recovery/#hc-800).

See [installing on the HC-800](/build/install/#hc-800) for the exact steps.

## openhc-debian: a Debian root, and Home Assistant

The flasher's **Home Assistant** choice installs
[openhc-debian](https://github.com/The1TrueJoe/openhc-debian) instead of
openHC's RAM image. Then it adds c4-ea-homeassistant's add-on (Home Assistant
and Music Assistant). The layout:

| Where | What |
|---|---|
| `sda3` `/boot/openhc-bzImage` | openHC's kernel, as always |
| `sda3` `/boot/openhc-initrd.gz` | a small **loader** (ACPI tables cpio + busybox), not openHC's initramfs |
| `sda4` `/openhc-root.ext4` | the Debian root, loop-mounted as `/` (sda4 itself is at `/mnt/ohc-host`) |
| `sda4` `/openhc/` | `/data`: openHC's settings, and HA's and MA's venvs and config |

The loader unpacks a new root left at `sda4:/openhc-root.ext4.gz` over the old
one at boot. That takes about 6 minutes for the ~1.8 GB root. `growroot` then
grows the root into the partition's free space, keeping room for `/data` and
for the next update's `.gz`. What `/data` already holds counts towards that
room, down to 1 GB.

### Updating it from the web page

The System page's **Software update** works on this box too. `updated` sees
`variant=debian-…` in `/etc/openhc-release`, follows openhc-debian's
releases, and compares `image_version=`. Installing does the following:

1. The ~450 MB zip is read as it downloads and never stored, since sda4 has
   well under twice that free. The root `.gz` goes to sda4, CRC- and
   space-checked, then renamed into place. The kernel and loader go to sda3.
   sda1, sda2, the MBR and the running root file are not written.
2. It reboots. The loader unpacks the new root.
3. The new root has no Home Assistant. `updated` noted the add-on's mode in
   `/data/ohc/addon-pending` before the reboot, so it now fetches the add-on
   and runs its `install.sh` (state `finishing`, retried every 5 minutes;
   log `/data/ohc/addon-install.log`). The venvs on `/data` are reused, so
   this takes minutes, not the 20+ of a first install.

Anything installed with `apt` by hand is replaced along with the root. There
is no boot-once on an update (the flasher's first install has one). A new
root that fails to boot makes the loader reboot again and again. The way out
is the GRUB menu over serial, or the ID button (Control4's factory restore).

Before this, `updated` read openHC's version from the release file, so its
Install would have put openHC's own initramfs over the loader. It also died
with SIGILL on its first HTTPS check: the runner's GCC built ring's C with
AVX, and the D525 is Bonnell. `packages/.cargo/config.toml` now pins
`-march=bonnell` for the x86_64 C shims.

Measured on the unit (2026-12-02, dev image over itself, HA and MA
installed): the download and write took ~8 min while HA ran. The unpack at
boot took ~6 min. The add-on re-add took ~6 min. The Zigbee bridge resumed
its network (channel 15). All four AirPlay endpoints came back.

The end-to-end run (2026-12-03) installed openhc-debian bf93bda, the first
build with this `updated`, `image_version=` and the growroot fix. The
download and write took ~2 min with the box idle. The unpack and HA re-add
together took ~12 min. `current` then read `bf93bda`. growroot had grown the
root by 830 MB: it counts what `/data` holds towards the 2.5 GB it keeps
free. Before that fix a replaced root stayed at 1.7 GB, and the HA re-add
filled it. A plain reboot after that brought back HA, MA, Zigbee (channel 15)
and AirPlay within 90 s.

## Serial: five 8250 UARTs in the ISA range

```
Serial: 8250/16550 driver, 5 ports, IRQ sharing enabled
ttyS0  0x3f8  irq 4    16550A
ttyS1  0x2f8  irq 3    16550A
ttyS2  0x3e8  irq 11   16550A
ttyS3  0x2e8  irq 10   16550A
ttyS4  0x2f0  irq 5    16550A
```

:::caution[ttyS4 is the trap]
The vendor config sets `CONFIG_SERIAL_8250_NR_UARTS=5` **and**
`CONFIG_SERIAL_8250_RUNTIME_UARTS=5`. That second symbol is the one that bites:
mainline defaults `RUNTIME_UARTS` to 4, and `ttyS4` — the Zigbee NCP — simply does
not appear if it is left alone.
:::

| tty | I/O | Role | Evidence |
|---|---|---|---|
| `ttyS0` | 0x3f8 | serial console @115200 | `console [ttyS0] enabled` |
| `ttyS1` | 0x2f8 | **rear RS-232 port 1** | held by `ioserver` (fd 16) |
| `ttyS2` | 0x3e8 | **rear RS-232 port 2** | held by `ioserver` (fd 18) |
| `ttyS3` | 0x2e8 | **IO-MCU (LM3S1162)** @115200 | `/dev/ttySStellaris -> ttyS3`, held by `ioserver` (fd 14) |
| `ttyS4` | 0x2f0 | **Zigbee EM357 NCP** | `/dev/ttySZigbee -> ttyS4` |

**The two rear RS-232 ports are host UARTs from userspace's point of view**, not
MCU-routed like the EA family's combo ports. Anything talking serial on this board
can use a plain `/dev/ttyS*`, which the EA family cannot.

One caveat, because it is a real conflict rather than a detail: the
[IO-MCU page](/shared/io-mcu/) records that the LM3S1162 image configures
UART1/UART2 as "the two user ports". If that reading is right, then either those
MCU UARTs go somewhere other than the rear jacks, or the host 8250s are bridged
*through* the MCU rather than wired straight to the transceivers. **A running
system cannot tell those apart** — the fd map looks identical either way.

`ttyS4` was sitting at 9600 when read, but nothing had it open — that's the
untouched 8250 default, not a measurement of the NCP's rate.

## Zigbee: an EM357, reflashed to EmberZNet 6.7.8 and served as a network radio

The NCP runs at **115200** (a bare ASH RST is answered with RSTACK at that rate
and no other) and needs no bootloader dance. An EZSP version query returns
**protocol 4, stackVersion 0x4720: EmberZNet 4.7.2 build 88**, from around 2012.
It also comes up as a coordinator on a formed network, channel 19, PAN 0x48B8.
That is the Control4 mesh it was paired into, stored in the NCP's own flash.

That firmware decides the stack, and Control4 itself reflashes the NCP from
images on its rootfs, so openHC does the same. The `zigbee` feature ships
**EmberZNet 6.7.8** (EZSP 8), the last EmberZNet line for the EM35x, and at
boot `zigbee` reads the running version over EZSP. When it's older, it asks
the NCP to launch its standalone serial bootloader, uploads the image over
XMODEM-CRC, runs it and checks the version again. Later boots only read it. An
upload that dies part-way leaves the bootloader resident, and the next boot
finishes the job (`packages/zigbee/src/ncp.rs`; `zigbee --info` and
`--flash <image.ebl>` by hand).

For the radio stack: by default **zigbee-bridge** runs it on the box and puts
the devices on MQTT ([Zigbee and Z-Wave](/shared/radios/)). It speaks EZSP 8,
which 6.7.8 meets. With `OHC_ZIGBEE_STACK=radio`, `zigbee` serves the port over
TCP instead (`OHC_ZIGBEE_TCP_PORT=6638`), and Home Assistant's ZHA drives the
radio from there. zigpy's bellows speaks both EZSP 4 and 8:

- ZHA → add integration → radio type **EZSP**, path
  `socket://<box>:6638`. Or just accept the discovered device: the box advertises
  `_zigbee-coordinator._tcp` with `radio_type=ezsp` and `serial_number=<eth MAC>`,
  the two keys ZHA's discovery reads.
- One client at a time. A new connection replaces the old one, so an HA restart
  isn't locked out by its own half-open socket. Connects and disconnects go to
  syslog (`zigbee:`).
- Verified 2026-10-02: `bellows info` over `socket://` read the version, EUI64
  `00:0f:ff:00:00:60:2d:6a` and the existing network, on two back-to-back
  connections.

The Control4 network was cleared on 2026-10-03 (`leaveNetwork` → `NETWORK_DOWN`,
then `NOT_JOINED` on a fresh session), after a zigpy-cli backup of it. The NCP
now has no network, and ZHA forms its own on first setup. With bellows on this
firmware, `leaveNetwork` returns `SUCCESS` and then sends `NETWORK_DOWN` as a
callback, so the stock `bellows leave` CLI waits forever. Call the API with a
timeout instead.

## IO: an LM3S1162 on ttyS3

```xml
<Device type="hc800">
  <bootloader>IRBootloaderSerialLM3S1162.bin</bootloader>
  <application>700-00165_LM3S1162_IoProcMultiConfig1162_03.26.15_2.8.0.507079-fw.bin</application>
</Device>
```

`hc250` uses the **same two files**; the EA boards and `amp1` use the TM4C images.

The rear panel per the owner of this unit: **6 IR outputs, 4 relays, 4 contact
inputs**, plus the two RS-232 ports. All of that hangs off the LM3S1162. There are
no host GPIO lines, no `/sys/class` entries and no device nodes for any of it.

Under openHC the kernel binds the part at boot from an ACPI table that ships in
front of the initrd (`board/hc800/acpi/ssdt-iomcu.asl`): a `control4,io-mcu`
serdev child of ttyS3, which keeps its IRQ 10. So ttyS3 has no `/dev` node of
its own, and the relays, contacts and IR appear as a gpiochip and lirc devices
with nothing in userspace attaching them. See [IO as GPIO](/shared/io-as-gpio/).

The table also names openHC's LM3S1162 image (`firmware-name`), so the driver
writes it over Control4's at boot, resetting the part through the device's ACPI
`_RST`. `restore` puts Control4's 03.26.15 back. See
[the IO-MCU firmware](/shared/io-mcu-firmware/).

The counts and pins come from the decoded stock config block 2
([pin maps](/shared/io-mcu-pinmap/)): six IR jacks and the front blaster on two
shared PWM carriers, four relays, four contacts.

The MCU's reset line is a host GPIO, so it can be held in reset or reflashed
without opening the case.

## GPIO: the ICH block, and the vendor's line names

`gpio_ich` (from `lpc_ich`) registers one chip: `base 206, ngpio 50`. Converting
the vendor's exports to **offsets within the chip**, which is what a modern kernel
and libgpiod want:

| openHC line name | vendor name | sysfs # | Offset | Dir | Value |
|---|---|---|---|---|---|
| `zigbee_reset` | `zigbee_reset` | 206 | **0** | out | 1 (released) |
| `id_button` | (gpio-keys) | 208 | **2** | in | active-low, `KEY_F5` |
| `wlan_disable` | `wlan_disable` | 220 | **14** | out | 0 |
| `lan_disable` | `lan_disable` | 221 | **15** | out | 0 |
| `reset_button` | `reset` | 230 | **24** | in | 0 |
| — (IO-MCU reset) | `io_reset` | 239 | **33** | out | 1 (MCU released) |
| `board_id0` | `board_id0` | 240 | **34** | in | 0 |
| `board_id1` | `board_id1` | 244 | **38** | in | 0 |
| `board_id2` | `board_id2` | 245 | **39** | in | 1 |

**The lines are named by the board device tree** (`board/hc800/hc800.dts`,
linked into the kernel by `BUILTIN_DTB`), so `gpiofind zigbee_reset` works. Offset
33, the IO microcontroller's reset, is left unnamed: the io-mcu device's ACPI
`_RST` drives it (`board/hc800/acpi/ssdt-iomcu.asl`), and nothing else should. The tree
gives `gpio_ich` a node under the LPC bridge (00:1f.0); one small kernel patch
(`patches/linux/0002`) gives `lpc_ich`'s GPIO cell the compatible that hands it
that node. The sysfs numbers are an artefact of a dynamic base.

**`GPIO_USE_SEL` reads `0x1f40f7cd`** at boot: pins 0, 2, 3, 6–10, 12–15, 22 and
24–28 are muxed as GPIO by the BIOS, so mainline `gpio-ich` takes every named
line with no patch. The vendor kernel forced pins 4 and 5 into GPIO mode itself;
mainline refuses lines the BIOS left un-muxed and answers `ENODEV` for them
(1, 11, 16–21, 23, 29–31). `ngpio = 50` is the chip, not the board.

**Offset 3 is unidentified.** It is muxed as GPIO, held by a driver on the
vendor OS (EBUSY), free on openHC, an input reading 1, and absent from the vendor
kernel's `gpio_led` and `gpio_keys_button` arrays.

### How the tree attaches (alongside ACPI)

The HC-800 boots with ACPI, and keeps it: `arch/x86/kernel/devicetree.c` takes
CPUs, interrupts and PNP devices from a tree only when ACPI is off, so the tree
adds nodes and replaces nothing it does not describe.

- **`BUILTIN_DTB`** is `board/common/patches/linux/0015-x86-of-builtin-dtb.patch`,
  ONE copy shared with the EA family (both x86 defconfigs list
  `board/common/patches` in `BR2_GLOBAL_PATCH_DIR`; the ARM boards never do). It
  links `CONFIG_BUILTIN_DTB_NAME="hc800"` into the kernel, because GRUB 0.97
  passes no tree. A tree from `kexec --dtb` still wins over the built-in one.
- **`board/hc800/hc800.dts`** is copied into `arch/x86/boot/dts/` by the
  generic `OHC_BOARD_DTS_HOOK` in `board/external.mk`, named by
  `BR2_OHC_BOARD_DTS` in `hc800_defconfig`.
- **Reaching the ICH.** `pci@80000000` (`device_type = "pci"`, `bus-range = <0 0>`)
  is what `pcibios_get_phb_of_node()` matches to the root bus; `lpc@1f`
  (`reg = <0xf800 …>`, devfn 00:1f.0) is what `pci_set_of_node()` matches to the
  LPC bridge. Only that one function is described, because **a PCI device with a
  DT node loses its ACPI companion** — verified: 00:1f.0 has an `of_node` and no
  `firmware_node`. The PNP devices under it (UARTs, etc.) are unaffected.
- **Reaching `gpio_ich`.** mfd-core gives a cell an `of_node` only when the cell
  has an `of_compatible`; `lpc_ich` sets none, hence the one-line
  `patches/linux/0002-mfd-lpc_ich-gpio-of-compatible.patch` (`intel,ich-gpio`).
  gpiolib then takes the chip's fwnode from its parent, and `dev_fwnode()`
  prefers the `of_node`, so `gpio-line-names` and the `&gpio` phandles that
  `gpio-leds` and `gpio-keys-polled` use resolve.

This replaced `ohc-hc800.c`, a C platform driver that registered the same LEDs
and button and could not name lines.

### LEDs and the ID button

Six LED channels on four physical LEDs, all active-high, read out of the vendor
kernel's own `gpio_led` array and confirmed against an EBUSY probe of every line
and the ICH's `GPIO_USE_SEL` register. The same tree describes them as
`gpio-leds`:

| LED | Offset | Trigger |
|---|---|---|
| `hc800:red:wifi` | 8 | none |
| `hc800:yellow:wifi` | 9 | none |
| `hc800:blue:wifi` | 10 | `timer` |
| `hc800:green:data` | 26 | none |
| `hc800:green:network` | 27 | none |
| `hc800:green:power` | 28 | `default-on` |

The ID button (offset 2) is a `gpio-keys-polled` input device,
`hc800-id-button`, emitting `KEY_F5` as the vendor's does (40 ms poll, 20 ms
debounce). It is the **factory-reset button**, read by GRUB and the stock
firmware; openHC exposes it and gives it no runtime job.

**Verified on hardware 2026-10-26** (kexec'd from the installed image, not
flashed): `/sys/firmware/fdt` present; `gpioinfo` shows the names and
`gpiofind io_reset` gives `gpiochip0 33`; the six LEDs register with the same
labels and triggers (`green:data` toggles, `blue:wifi` blinks 500/500); one ID
button press read `EV_KEY 63` down, then up 246 ms later; and nothing else moved:
ttyS0–4, `\_SB_.PCI0.SBRG.UAR4` still an ACPI PNP device, IO-MCU on ttyS3
(4 relays, 4 contacts, 8 IR), Zigbee on tcp 6638, `iTCO_wdt`, `i801` and the HDA
card.

## Network

**Wired:** `10ec:8168`, driven by Realtek's out-of-tree `r8168` in the vendor
kernel. Mainline's `r8169` covers this device; that's what openHC uses.

**Wi-Fi:** USB, not PCIe — `0bda:8172` on the internal EHCI root hub, an
**RTL8192SU**, driven by the in-tree staging driver:

```
r8712u: Staging version
usb 1-7: r8712u: Boot from EFUSE: Autoload OK
usb 1-7: r8712u: Loading firmware from "rtlwifi/rtl8712u.bin"
```

Two useful consequences: the driver is **already in mainline staging**, and its
firmware file is shipped by Buildroot's `linux-firmware` package, verified in the
2024.02.9 file list. No vendored blob and no post-build lift needed, unlike the
CA-1.

The module is marked **RTL8191SU** (the USB descriptor says "RTL8191S WLAN
Adapter"), on internal port 1-7; under the vendor's 3.16 it was `wlan0`
(`r8712u` sets `wireless_handlers` and registers no wiphy, so it was wext-only,
station-only). Mainline's `rtl8xxxu` does not cover it, and staging `r8712u` has
since been **deleted**, so on openHC there is no `wlan0`. `board.env` leaves
`OHC_WIFI_IFACE` empty, which the AP fallback and netmon read as "no radio".

`wlan_disable` and `lan_disable` GPIOs can hard-disable either radio or NIC.

## Audio: four independent outputs, line in, network players per output

```
card 0: HDA Intel at 0xfe978000 irq 16
codec#2: Realtek ALC888-VD (0x10ec0888), subsystem 0x14a4d102
```

All jacks are on the rear. The BIOS pin defaults are right except for one label
(0x1b says "front headphone"; it's the second rear line output):

| Node | Converter | Jack | openHC output |
|---|---|---|---|
| `0x14` | DAC `0x02` | Line Out, rear RCA | `analog1`, "Analog 1" (PCM dev 0) |
| `0x1b` | DAC `0x03` | 2nd line out, rear RCA | `analog2`, "Analog 2" (PCM dev 2) |
| `0x1e` | `0x06` | S/PDIF coax, rear | `coax`, "Coax (S/PDIF)" (PCM dev 1) |
| `0x11` | `0x10` | internal, to the ADV7513 | `hdmi`, "HDMI" (PCM dev 3) |
| `0x1a` | ADC | Line In, rear RCA | input `linein` |

### Making them independent

Mainline's generic HDA parser mirrors Analog 2 onto Analog 1 and HDMI onto coax.
Two codec hints split them, loaded at probe from `/lib/firmware/hda-hc800.fw`
(`snd_hda_intel.patch=` is on the kernel's built-in command line):

- `indep_hp`: Analog 2 gets its own DAC and its own PCM ("Alt Analog").
  `S46audio` switches the "Independent HP" control on at boot.
- `indep_dig_outs`: coax gets its own PCM ("Alt Digital"). **This hint isn't in
  mainline.** `board/hc800/patches/linux/0001` adds it to `hda/codecs/generic.c`:
  the second digital output gets its own `hda_multi_out`, IEC958 controls (index
  16) and PCM, instead of being a follower of the first.

Hardware levels sit at 0 dB. Each endpoint has its own software volume, set from
the app playing to it.

### Endpoints

`audiod` (packages/audiod, started by `S92ohcaudiod`) owns audio. It turns
`board.env`'s outputs into ALSA `dmix` devices (`ohc_analog1`, …) and the input
into a `dsnoop`, all at 44.1 kHz so nothing resamples, and supervises:

- **Spotify Connect** — one librespot per endpoint
- **AirPlay** — one shairport-sync (classic AirPlay) per endpoint; each hashes
  its device ID from its name, so they are distinct devices
- **Sendspin** — one `sendspin-cli` per endpoint, on port 8928+n, announced
  over mDNS for a Sendspin server (Music Assistant) to find; any server on the
  network may play to it (`--allow-unpaired`)
- **Squeezelite** — one `squeezelite` per endpoint; it finds a Logitech Media
  Server (or Music Assistant's Squeezelite provider) by autodiscovery, under a
  MAC derived from its output, so the server keeps knowing it
- **Input routes** — `alsaloop` from an input to an output, live

Any number of endpoints can share an output; they mix. Out of the box only
AirPlay is on, one endpoint per output. Each kind is switched on or off per
output in the web UI (an output's **Players**): on adds an endpoint named
`<product> <output>`, off removes it. In `audio.json` a kind is on for an output
when its list has an endpoint on that output; a kind missing from a saved file
gets its default (AirPlay on everywhere, the rest off).

The map is **configuration**, so it is REST — the web UI's Audio panel, or:

```sh
curl http://<box>/audio/api/audio
curl -X PUT http://<box>/audio/api/audio/endpoints -H 'content-type: application/json' -d '{
  "spotify": [{"name": "Living Room", "output": "analog1"}, {"name": "Patio", "output": "analog2"}],
  "airplay": [{"name": "Den", "output": "hdmi"}],
  "sendspin": [{"name": "Den", "output": "hdmi"}],
  "squeezelite": [],
  "routes":  [{"input": "linein", "output": "analog2"}]
}'
```

What is **running** is live state, on the box's MQTT broker:
`<base>/state/audio/map` (outputs, inputs, the lists, and every instance with
its `running` flag). Saved to `/data/ohc/audio.json` — `/data` is the `openhc`
directory on `sda4`, mounted by `S08ohcdata`, because the root here is RAM.

### HDMI audio

HDMI picture needs no driver (the ADV7513 runs strapped off the LVDS
deserialiser). HDMI audio needs the encoder to take S/PDIF in, with N=6272 for
44.1 kHz. It was found that way, and `ohc-adv7513-audio` re-asserts those
registers whenever a sink's hot-plug goes high, since a replug can reset the
part.

## Video: a real GPU, a fixed 720p pipe, and one missing piece

Two video chips are instantiated on the **SMBus** by the vendor's board code:

```
i2c i2c-6: new_device: Instantiated device ths8200 at 0x21
i2c i2c-6: new_device: Instantiated device adv7511 at 0x72
ths8200 6-0021: THS8200 Chip Detect SUCCESS!
  ##-- c4_adi_7513 --##  Chip Detect SUCCESS!
  ##-- c4_vid_conf --##  Intialized to 720p
```

A TI THS8200 video DAC and an ADI ADV7513 HDMI transmitter are fitted and
responding, and the vendor stack drives them to 720p at every boot. The hardware
matrix once called this board "none (headless)"; that is wrong at the silicon
level. (`i2c-0..i2c-5` are `i915 gmbus` buses; only `i2c-6` is the SMBus.)

### How the pipe is fed

`i915` is builtin in the vendor kernel and brings up `inteldrmfb` at
1280x720x32. The connector topology is the interesting part:

```
card0-LVDS-1   connected     edid: 0 bytes    modes: 1280x720
card0-VGA-1    disconnected
```

**Connected, with a zero-byte EDID and exactly one mode.** There is no display
negotiating anything — the timings come from the **BIOS VBT**, and the LVDS port
is wired to the THS8200/ADV7513 pair. Mainline i915 parses the same VBT, so a
modern kernel should light this pipe identically with no board code at all.

The LVDS goes to a **DS90CF386MTD**, which deserialises it to parallel RGB, and
that RGB feeds both the THS8200 and the ADV7513. That is why HDMI picture works
with nothing configuring the ADV7513: it runs in its strapped default mode. CEC,
EDID, InfoFrames and HDMI audio still need it over I2C.

### The split that matters for a port

The two external chips are configured in different places, and only one of them
is free:

- **THS8200 is configured in-kernel, and it is GPL.** `ths8200.ko` is 11 KB and
  exports `ths8200_set_720P` / `_powerup` / `_powerdown`, driven by
  `c4_vid_conf.ko` (`Intialized to 720p`). Straightforward to redo from
  `/dev/i2c-6`.
- **ADV7513 is not configured at all — on OS 3.x nothing drives it.**
  `c4_adi_hdmi.ko` is only an i2c chardev shim (`ioctl` read/write byte and
  block, major 250, device `c4_adi_7513`). An earlier version of this page said
  `/control4/lib/libvidcfg.so` did the register writes. It does not: that
  library's symbol table contains only **i.MX8MQ** classes
  (`hdmi_video_imx8mq`, `device_video_output_imx8mq`) and no Intel or ADV7513
  implementation. `ioserver` asks
  `vidcfg::hdmi_object_factory::get_hdmi_interface()` for one and carries the
  string `Caught Exception (%s) while creating hdmi interface.`

  On a live unit the evidence is unambiguous: `/tmp/intel_hdmi`, which
  `ioserver` creates on success, **does not exist**, and `/dev/c4_adi_7513` and
  `/dev/c4_vid_conf` are **not created as device nodes at all** — despite both
  modules registering char majors (250 and 249). Nothing opens the shim.

  **So HDMI output on this board is unproven even under the vendor OS.** The
  component path through the THS8200 is the one that is actually driven, and it
  is driven in-kernel. Getting HDMI under openHC means writing the ADV7513 setup
  from the datasheet, or recovering the OS 2.10 userspace that had it — mainline's
  `drm/bridge/adv7511` wants a device-tree bridge attachment and cannot bind to
  x86 i915, so it is a userspace i2c job either way.

openHC now builds `CONFIG_DRM=y`, `CONFIG_DRM_I915=y`,
`CONFIG_DRM_FBDEV_EMULATION=y`, `CONFIG_FB=y` and `CONFIG_FB_DEVICE=y` so the
boot splash has a `/dev/fb0`. That lights the pipe and draws into it; **whether
a TV sees it is unproven** until the ADV7513 side is written.

:::caution[Two kconfig traps]
`DRM_FBDEV_EMULATION` selects `FB_CORE`, **not** `FB`, and `FB_DEVICE` — which
creates `/dev/fbX` — defaults to the value of `FB`. Set only the emulation
symbol and you get a working framebuffer console with no node for userspace to
open. And leave `FRAMEBUFFER_CONSOLE` **off**: fbcon clears the framebuffer when
it takes the surface, which is what ate the EA's first splash.
:::

### The output that does work, and how openHC drives it

The THS8200 is configured, in-kernel, at every vendor boot — and the vendor
driver exposes its live register state at `/proc/driver/ths8200/dump`. Reading
that off a working unit gives a **known-good 720p60 register set that was never
reconstructed from a datasheet**, and every timing in it cross-checks against
CEA-861 exactly:

| register | value | decodes to | 720p60 |
|---|---|---|---|
| `DTG1_TOT_PIXELS` | `0x06,0x72` | htotal 1650 | 1650 |
| `DTG1_FRAME_SZ` | `0x27,0xee` | vtotal 750 | 750 |
| `DTG1_SPEC_A` | `0x28` | hsync 40 | 40 |
| `DTG1_SPEC_B` | `0x6e` | hfront 110 | 110 |
| `VERSION` | `0x04` | the chip answering | — |

That agreement is what makes the capture trustworthy: it validates both the dump
and mainline's GPL `ths8200_regs.h`, independently.

All 138 registers are in `board/hc800/video/ths8200-720p60.regs`, and
`packages/ths8200` replays them over `/dev/i2c-6` at boot (`S47video`). The
tool reads `VERSION` first and refuses to write unless it reads `0x04`, so a
wrong bus or address costs a message rather than 138 stray writes into whatever
else answers. The register values are data, not compiled in — re-capturing from
hardware does not mean rebuilding the image.

### It costs almost nothing to use

Measured on the live unit, writing a full 1280x720x32 frame to `/dev/fb0`:

```
3686400 bytes (3.5MB) copied, 0.008101 seconds, 434.0 MB/s
```

**~8 ms of CPU to repaint the entire screen**, and ~13 ms/frame end to end from
a RAM source — a ceiling around 77 fps for pure blit. So a splash is free, a
status screen that repaints on change is unmeasurable, and only something
*animating* costs real CPU (~24% of one core at 30 fps, for the blit alone).
Getting pixels onto the panel is not the expensive part; rasterising them is.

### What the screen shows by default

**The splash.** `S01splash` draws the openHC banner through i915's fbdev
emulation at boot, and `S40net` redraws it with the box's address. A fresh
image starts no browser and opens no listener for the screen.

The full-screen web view is opt-in: **Display → Show a web page on the
controller's own screen** in the web UI (`POST /api/display`, kept on `/data`
in `display.conf` because `/opt` is the initramfs here) has `S95ohc-display`
run `webview` on WPE's DRM platform, described next. Turning it off stops the
view and puts the splash back, no reboot.

### Can it run WPE WebKit?

Yes — with one large caveat.

Mesa 24.0.9's **`i915` gallium driver explicitly claims `0xa001 "Intel(R)
Pineview"`**, this exact chip. Because Mesa provides real EGL + GBM + dmabuf,
it runs WebKit's own **WPE Platform API**: openHC's `webview` on WebKit's **DRM
platform**, which renders on the GPU into GBM buffers and scans them out on KMS
with no compositor and no copies. The EAs run the same stack on Mesa's sgx
driver ([EA graphics](/ea/graphics/)).

Two prerequisites are config, not code:

- The DRM platform (`BR2_PACKAGE_WPEWEBKIT_WPE_PLATFORM_DRM`, an option openHC
  adds to Buildroot in `build/buildroot-patches/0005`) depends on GBM with
  format-modifier support (Mesa's has it) and on `BR2_PACKAGE_HAS_UDEV`
  (libinput), which the HC-800 has since it moved from busybox mdev to eudev.
- wpewebkit needs `BR2_TOOLCHAIN_BUILDROOT_CXX`, `BR2_INSTALL_LIBSTDCPP` and
  `BR2_USE_WCHAR`. Without them kconfig drops wpewebkit **silently** — the build
  succeeds and the engine is simply absent.

**Keyboards and mice** need nothing of openHC's own: the DRM platform reads them
through libinput on eudev's seat, hotplug included, so a USB keyboard and mouse on
the front port (or a hub on it) drive the page. What it lacks is a cursor. WPE's DRM
cursor uses the cursor plane through atomic KMS, and i915 leaves atomic off on
pre-Ironlake parts (`i915.nuclear_pageflip=N`), so the page draws its own cursor,
the same one as the EAs (see the EA graphics page).

**The caveat is the fragment shader.** From `i915_screen.c` and `i915_reg.h`,
i915g offers GLSL **1.20** (GL 2.1 / GLES 2.0), **64 ALU + 32 TEX
instructions**, 4 texture indirections, **`MAX_CONTROL_FLOW_DEPTH = 0`** (every
`if` is flattened), **32 vec4 uniforms**, 10 varyings, one render target — and
**vertex shaders run on the CPU** via draw/gallivm. That is Shader-Model-2.0
class. Simple TextureMapper blits will compile; rounded-rect clips, blurs and
filters will not.

So build Mesa with **both** `GALLIUM_DRIVER_I915` and `GALLIUM_DRIVER_SWRAST`
and choose at runtime (`GALLIUM_DRIVER=i915` vs `llvmpipe`). llvmpipe is the
correctness fallback, but it wants `BR2_PACKAGE_MESA3D_LLVM` — a very long build
— and the D525 is **SSSE3-only, no SSE4.1/AVX**, 2c/4t at 1.8 GHz. Expect
single-digit to low-teens fps at 720p.

### What Control4 actually shipped

Worth knowing before assuming the GPU was ever exercised: **OS 3.x has no
graphics stack on this box at all** — no GL, no EGL, no Mesa, no X, no navigator
process. On-screen was an OS 2.10-and-earlier feature. The 2.10 GPL index
(`src-2.10.0.540110-res.xml`, 301 entries, and it covers `linux-3.16.38` — this
board's kernel) shows the UI stack was **DirectFB 1.4.2 / 1.6 plus GStreamer
1.10.3**. No Mesa, no X, no EGL anywhere in it. Control4 never used this GPU's
3D engine; the on-screen navigator was a 2D framebuffer UI.

(Mesa is MIT-licensed and so would not be *obliged* to appear in a GPL drop —
but DirectFB's presence is the positive evidence, not Mesa's absence.)

## Everything else that showed up

- **Watchdog:** `iTCO_wdt` (Intel TCO v1.11), and the vendor userspace actually
  runs `/sbin/watchdog -t 10 /dev/watchdog`.
- **RTC:** `rtc_cmos`, a normal PC CMOS RTC. Every other board in this tree needed
  an I²C RTC hunt; this one does not.
- **Thermal and the fan:** four ACPI cooling devices, and a fan the Winbond
  W83627UHG already regulates. The CPU temperature is `temp2` (CPUTIN) on hwmon
  `w83627uhg`, 46 °C idle and 53 °C under a 4-thread load; `coretemp` reads about
  40 °C low (no TjMax), so it is useful only as a relative signal. The BIOS leaves
  `pwm2` in Smart Fan IV (`pwm2_enable = 4`) holding CPUTIN at 75 °C ± 1 °C, max
  output 200/255; all of it is writable. `pwm1` drives nothing (fan1 reads
  0 rpm), and `temp1_max` reads −67 °C, an uninitialised limit.
- **CV1842APAG:** on neither bus (`lspci` and an `i2c-6` scan account for
  everything else), so analog, glue or power, likely in the video path.
  Identifying it needs the silkscreen or tracing.
- **`flash-bios` in `/etc/init.d`** — the BIOS is field-flashable from Linux on
  this board. Not touched, not needed, and worth remembering as a way to brick a
  unit.
- **`/proc/config.gz` is present**, which made the vendor's kernel config directly
  readable rather than inferred. That's where `SERIAL_8250_RUNTIME_UARTS=5` came
  from.
- **Plain `scp` does not work** against this unit, and the failure isn't obvious:
  modern OpenSSH `scp` speaks SFTP, and the vendor's dropbear has no
  `sftp-server`, so it dies with `subsystem request failed on channel 0`. Use
  `scp -O` to force the legacy protocol, or pipe through `ssh`. Both were verified
  byte-for-byte. The SSH helper also races the dropbear pty handshake under
  `sshpass` roughly one connection in three and fails with "Permission denied";
  it works on retry, and a single `ControlMaster` session avoids it entirely.

## What this means for the port

The HC-800 is the **cheapest board in this repository to bring up**, ahead of even
the CA-1:

1. **Every driver it needs is mainline and has been for a decade** — `ahci`,
   `r8169`, `snd_hda_intel`, `i2c_i801`, `lpc_ich`/`gpio_ich`, `iTCO_wdt`, `8250`,
   `ehci`/`uhci`. The only staging component is the USB Wi-Fi. There's no SoC
   resurrection work and no de-device-tree patching. The only board DTS is a
   small one for the front panel and line names, and the kernel patches are a
   small ALSA hint, the one-line `lpc_ich` compatible and the `BUILTIN_DTB` patch
   shared with the EA family.
2. **The boot chain is a text file.**
3. **No image-size ceiling.** GRUB is not CEFDK.
4. **It's a PC, so it isn't a family.** Nothing about it generalises, which is
   why `board/hc800` is standalone with no shared base.

What is *not* solved by any of that's the Control4-specific IO: the LM3S1162 on
`ttyS3` still needs the [DLE/STX protocol](/shared/io-mcu/) implemented
before the IR outputs, relays and contacts do anything. That work is shared with
the EA family and with the HC-250.

## Open questions

- **The LM3S1162 profile table**, whether the image carries a per-board table
  like the decoded TM4C one. This would settle the six-jacks-versus-four-timers IR
  conflict and confirm the 4/4 relay/contact counts from firmware rather than from
  the panel.
- **Whether the two rear RS-232 jacks are wired to the host 8250s or bridged
  through the MCU's UART1/UART2.**
- **Whether the ADV7513/THS8200 video path terminates at a connector** on this
  revision.
- **BIOS boot-device options**, whether USB boot is available, which would give a
  second install path that touches the SSD not at all. Requires a serial console
  at power-on.
