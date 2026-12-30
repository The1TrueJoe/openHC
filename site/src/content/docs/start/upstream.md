---
title: Upstream contributions
description: Changes from openHC work that other projects have accepted.
sidebar:
  order: 3
---

When a fix belongs in another project, it goes upstream. openHC carries its
own copy only until the upstream release reaches the build.

This page lists only changes a maintainer has accepted. Patches still under
review are not listed until they are merged or applied.

## Accepted

| Project | Change | Accepted | Upstream | Why openHC needed it |
|---|---|---|---|---|
| Linux (ALSA) | ALSA: hda/generic: Add indep_dig_outs hint | 2026-11-04 | [`dddc85c16`](https://git.kernel.org/pub/scm/linux/kernel/git/tiwai/sound.git/commit/?id=dddc85c161758963d7d9aced4882e3cd6f2e8c61) in sound.git for-next | The HC-800's HDMI output and coax jack play separate streams. |
| Linux (IIO) | iio: potentiometer: mcp4018: Add Analog Devices AD5246 (6 patches) | 2026-11-26 | [`8bbc156a5b45`](https://git.kernel.org/pub/scm/linux/kernel/git/jic23/iio.git/commit/?id=8bbc156a5b456d7869d43120642c463c5fcd1e78) and five before it in iio.git testing | The EA-3 v2 sets its fan speed through an AD5246 rheostat. |
| Linux (ASoC) | ASoC: ti: omap-mcbsp: TDM slots for generic cards (2 patches) | 2026-12-08 | [`313b4535416a`](https://git.kernel.org/pub/scm/linux/kernel/git/broonie/sound.git/commit/?id=313b4535416a45fcb1ec9e45d6addfe251cfe873) and [`81cc0254cecd`](https://git.kernel.org/pub/scm/linux/kernel/git/broonie/sound.git/commit/?id=81cc0254cecd76353037d4ec7ec394110119bfe1) in sound.git for-7.5 | The HC-250's audio card sets the McBSP bit clock for its TDM frame without a machine driver. |
| Linux (USB) | usb: ehci-pci: Intel CE5300 TDI EHCI support (2 patches) | 2026-12-03 | [`6fa258721873`](https://git.kernel.org/pub/scm/linux/kernel/git/gregkh/usb.git/commit/?id=6fa258721873ad476e3eaf2e829ce57519a28f80) and one before it in usb.git usb-next | Without it the EA's EHCI controller never enters host mode, so nothing plugged into its USB ports is seen. |
| Linux (DSA) | net: dsa: b53: mirror CPU-bound frames to port 5 when port 8 is unused | 2026-12-20 | [`88c9578b625e`](https://git.kernel.org/pub/scm/linux/kernel/git/netdev/net-next.git/commit/?id=88c9578b625e9f79217bab3aef1ca6697d5d08f8) in net-next | The EA-3's switch reaches the CPU through port 5, so without it STP and other link-local frames never reach Linux. |
| Linux (net) | e1000: always cancel the reset task in e1000_remove() | 2026-12-26 | [`0046ebb6ff54`](https://git.kernel.org/pub/scm/linux/kernel/git/netdev/net.git/commit/?id=0046ebb6ff54a01cda7371e06b4c922dd8155982) in net | Found while adding phylink support to the EA's e1000: unbinding the driver during a reset could free it under the reset task. |
| Buildroot | package/nqptp: bump to version 1.2.9 | 2026-10-26 | [`04b8e19efd`](https://gitlab.com/buildroot.org/buildroot/-/commit/04b8e19efd4b7085583cdc3fe099890a04abbc9e) | shairport-sync 5.6 needs nqptp's newer clock interface; without it AirPlay 2 does not play. |
| shairport-sync | Give each later instance its own D-Bus and MPRIS name, made from its name | 2026-11-01 | [#2324](https://github.com/mikebrady/shairport-sync/pull/2324) | Each AirPlay endpoint on one controller gets its own D-Bus name. |
| shairport-sync | Add dbus_nametag to name each instance's D-Bus and MPRIS interfaces | 2026-11-03 | [#2330](https://github.com/mikebrady/shairport-sync/pull/2330) | Same, with a name the config chooses. |
| gl4es | src/gl: Track GL_FOG_HINT and reject invalid modes | 2026-10-28 | [#526](https://github.com/ptitSeb/gl4es/pull/526) | Minecraft on the EA's PowerVR SGX 545. |
| gl4es | src/gl: Add LIBGL_VERTEXFOG for per-vertex fixed-pipeline fog | 2026-10-28 | [#527](https://github.com/ptitSeb/gl4es/pull/527) | Minecraft on the EA's PowerVR SGX 545. |
| gl4es | src/gl: Draw GL_LINE_STRIP arrays as elements on PowerVR SGX 545 | 2026-10-28 | [#528](https://github.com/ptitSeb/gl4es/pull/528) | Minecraft on the EA's PowerVR SGX 545. |
| gl4es | src/gl: Report GL_ACTIVE_TEXTURE and GL_CLIENT_ACTIVE_TEXTURE from gl4es state | 2026-10-28 | [#529](https://github.com/ptitSeb/gl4es/pull/529) | Minecraft on the EA's PowerVR SGX 545. |
| gl4es | src/gl: Accept GL_TEXTURE_MAX_ANISOTROPY as a no-op without anisotropic filtering | 2026-10-28 | [#530](https://github.com/ptitSeb/gl4es/pull/530) | Minecraft on the EA's PowerVR SGX 545. |

## Still carried in openHC

Accepted is not the same as released. Until a release with the change reaches
the build, openHC keeps its own copy:

- **ALSA `indep_dig_outs`**:
  `board/hc800/patches/linux/0001-ALSA-hda-generic-Add-indep_dig_outs-hint.patch`,
  until the kernel openHC builds contains it (expected in 7.5).
- **AD5246 in mcp4018**:
  `board/ea/common/patches/linux/0026` to `0029`, until the kernel openHC
  builds contains the series (expected in 7.5).
- **McBSP TDM slots**:
  `board/hc250/patches/linux/0001` and `0003`, until the kernel openHC builds
  contains them (expected in 7.5).
- **EHCI CE5300 support**:
  `board/ea/common/patches/linux/0014-ehci-ce5300-1` and `-2`, until the
  kernel openHC builds contains them (expected in 7.5).
- **b53 CPU mirror to port 5**:
  `board/ea/common/patches/linux/0019-net-dsa-b53-cpu-mirror-port5.patch`,
  until the kernel openHC builds contains it (expected in 7.5).

The e1000 reset fix was never carried in openHC.

openHC also carries other people's upstream fixes until its base has them:

| Patch | Upstream | Drop when |
|---|---|---|
| `board/hc250/patches/linux/0002-clocksource-drivers-timer-ti-dm-...am654.patch` | mainline `0d3a67b1954a`, in 7.4-rc1 | the kernel is 7.4 or later, or 7.3.y picks it up |
| `build/buildroot-patches/0006-package-shairport-sync-security-bump-version-to-5.6.2.patch` | Buildroot master, 2026-10-27 | `build/buildroot.ref` moves past 2026-11-10 |
| `build/buildroot-patches/0007-package-shairport-sync-bump-to-version-5.6.3.patch` | Buildroot master, 2026-11-10 | same as 0006 |

The shairport-sync D-Bus names are no longer carried: both pull requests are in
shairport-sync 5.6.3, which openHC builds.

The gl4es fixes are no longer carried:
[openhc-minecraft](https://github.com/The1TrueJoe/openhc-minecraft) builds
gl4es at upstream `c1d7d014`, which includes all five.
