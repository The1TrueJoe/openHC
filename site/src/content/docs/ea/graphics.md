---
title: Graphics on the PowerVR SGX545
description: "GLES2 on a Series5 PowerVR with an open stack: the powervr_sgx kernel driver, its open microkernel and Mesa's sgx driver."
sidebar:
  order: 10
---

**The EA's GPU runs a fully open stack:** [powervr_sgx](https://github.com/The1TrueJoe/powervr_sgx)
0.2.4, a DRM kernel driver, an open microkernel and a Mesa gallium driver for the
SGX545. No Intel or Imagination code runs on the box, and the userspace is
native 64-bit. The on-screen web view is the HC-800's: WebKit's WPE Platform DRM
display, on Mesa.

Until this, the GPU ran Intel's 32-bit Cedarview DDK 1.7 under IA32 emulation,
on a port of its GPL kernel driver. That story is in
[The impossible GPU](/log/the-impossible-gpu/).

## The stack

| Layer | What | Where it comes from |
|---|---|---|
| Kernel driver | `powervr_sgx`, render-only (`/dev/dri/renderD128`) | powervr_sgx's `drm/powervr_sgx`, copied to `drivers/gpu/drm/powervr_sgx` by its linux extension (`BR2_LINUX_KERNEL_EXT_POWERVR_SGX`) |
| Microkernel | `/lib/firmware/powervr_sgx/sgx545.usse` (MIT) | built from powervr_sgx's `ukernel/` for the SGX545 only (`BR2_PACKAGE_POWERVR_SGX_FIRMWARE`) |
| Display | `ce5300-drm`: the display controller and the HDMI transmitter, at the monitor's preferred 480p, 720p or 1080p (`/dev/fb0` through fbdev emulation). It replaces `simpledrm` on CEFDK's framebuffer early in boot; `ce5300_drm.takeover=0` keeps `simpledrm` | `board/ea/common/kernel/drivers/gpu/drm/ce5300`, see [display](/ea/display/) |
| GL | Mesa 26.2.5 with the `sgx` gallium driver: EGL, OpenGL ES 2.0, GBM | Buildroot's `mesa3d` with powervr_sgx's `mesa/` overlay (`BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_SGX`) |

All three come from powervr_sgx's own Buildroot external tree (its `buildroot/`).
openHC pins one powervr_sgx version, in
`board/ea/common/patches/powervr-sgx/powervr-sgx.hash`: `build/build.sh` downloads
that release, checks it against the hash, and adds its tree to `BR2_EXTERNAL` for
the EA boards. A daily workflow opens a pull request to bump the pin when powervr_sgx
publishes a release; releases in the pinned major version merge on their own once
CI passes, and a new major waits for review. To try a development commit, a
defconfig layer sets `BR2_PACKAGE_POWERVR_SGX_VERSION="<sha>"` and
`BR2_PACKAGE_POWERVR_SGX_VERSION_DEV=y`.
`features/sgx` selects the SGX545 alone, so nothing for the other SGX cores is built.
| Web view | WPE WebKit's DRM platform, run by `webview` | Buildroot's `wpewebkit` (WPE Platform, `build/buildroot-patches/0005`) |

The GPU only renders. Mesa's kmsro pairs it with the display device:
- With `ce5300-drm`, a buffer to show is a ce5300 dumb buffer, contiguous memory the display controller scans out, imported into the SGX through PRIME. Nothing is copied; kmscube measured 289 fps at 480p.
- With `simpledrm`, a buffer to show is a simpledrm buffer that simpledrm copies to the CEFDK framebuffer, at 720x480 only (see [the simpledrm fallback](#simpledrm-the-720x480-fallback)).

The driver loads the microkernel when it probes and starts the GPU itself, so
nothing runs at boot for the GPU. On the bootstrap kernel `powervr_sgx` is a
module (udev loads it from p1). The real kernel builds it in, and the
microkernel with it (`EXTRA_FIRMWARE`, `build/mk-real-kernel.sh`), because it
probes before p1 is mounted.

dmesg on a good boot (an EA3, 2026-11-15):

```
[drm] Initialized simpledrm 1.0.0 for 7fc00000.framebuffer on minor 0
powervr_sgx 0000:01:02.0: [drm] SGX core id 0x01150000 revision 0x0001000e: Intel CE5300 (SGX545 1.0.14)
powervr_sgx 0000:01:02.0: [drm] powervr_sgx/sgx545_ukernel.bin: open microkernel ukernel-v0.2.1, interface 1.0, features 0x2
powervr_sgx 0000:01:02.0: [drm] microkernel started
[drm] Initialized powervr_sgx 1.0.0 for 0000:01:02.0 on minor 1
```

Then `ce5300-drm` takes the display over from simpledrm (`card0` goes away),
and the display card is the one `/sys/class/drm/card*-HDMI-A-1` belongs to.
`card1` and `renderD128` are the GPU.

`kmscube` is in the image as a GL check: `kmscube -D /dev/dri/card<display>` draws a
spinning cube on the display. Stop the web view
first, since only one program can drive the display. Run over ssh, give it a
stdin that stays open (`sleep 60 | kmscube ...`): it quits on the first byte,
or the end, of its input.

A job that hangs the GPU is reset (`job timed out ...; resetting`, then
`microkernel started again`); the GL context that caused it is reported lost
and other clients carry on.

## What the panel shows

**The splash, by default.** `S01splash` draws the openHC banner on `/dev/fb0` at
boot and `S40net` redraws it with the box's address once the network is up.
Nothing starts a browser: a fresh image runs no webview and opens no listener
for the panel.

The on-panel web view is opt-in. In the web UI, **Display → Show a web page on
the controller's own screen** (`POST /api/display`, kept in
`/opt/ohc/display.conf`) has `S95ohc-display` start `webview` on WPE WebKit's
DRM display, loading the dashboard webd already serves (or any URL you give
it). Turning it off stops the view and redraws the splash, no reboot. The
script and `webview` are the HC-800's too (`packages/webview`).

## The web view on the GPU

The EA and the HC-800 run one webview stack: WebKit's WPE Platform DRM display.
On the EA, Mesa's `sgx` driver renders and `ce5300-drm` scans out
([issue #55](https://github.com/The1TrueJoe/openHC/issues/55) has the history).

**Nothing is copied.** The web process opens a GBM device on the display card, so
kmsro allocates each frame as a ce5300 dumb buffer and the SGX renders into it
through PRIME. WebKit hands the frame to the UI process as a dma-buf (its
`EGLImage` swap chain), and the UI process puts that buffer on the primary plane.
On a running view the web process holds `renderD128` and dma-bufs, and
`/sys/kernel/debug/dri/<display>/state` shows the plane scanning a 1280x720 `XR24`
buffer allocated by `webview`. Neither process holds a frame-sized shared-memory
buffer, which is what WebKit's `SharedMemory` swap chain (a `glReadPixels` per
frame) would show.

**Tiles are painted on the GPU too.** WebKit 2.50 paints layer tiles with Skia,
either on the GPU or on CPU worker threads. On the EA, `board.env` sets
`OHC_DISPLAY_PAINT=gpu`, and `S95ohc-display` turns that into
`WEBKIT_SKIA_CPU_PAINTING_THREADS=0`.

Measured on an EA-1 at 1280x720 (2026-12-02, main 4c981be: Mesa 26.2.5 `sgx`,
powervr_sgx 0.2.2, WebKit 2.50). No monitor was attached, so a 720p EDID went in
through DRM's `edid_override`, and the pictures were read back from the scanned-out
buffer. Frame rate is `requestAnimationFrame` over 10 s windows; CPU is the
whole box, four threads:

| Page | Frame rate (p95 frame) | CPU, GPU painting | CPU, WebKit's default (CPU and GPU) |
|---|---|---|---|
| the dashboard, idle | n/a | 2% | 5% |
| six cards animated with CSS transforms | 61.5 fps (17 ms) | 10% | 9% |
| full-screen repaint every frame (gradient and text) | 18.1 fps (65 ms) | 14% | 55%, at 13.1 fps (93 ms) |
| 2D canvas, 200 rectangles a frame | 29.3 fps (47 ms) | 18% | 18% |

- Animations that only move layers run at the full 60 Hz, for about a tenth of the
  CPU.
- A page that repaints the whole screen every frame is limited by painting, not by
  presenting. With CPU painting, two Skia worker threads take about 85% of a core
  each. On the GPU it runs faster and leaves the CPU mostly idle.
- The dashboard painted on the GPU differs from the CPU-painted one only in text
  anti-aliasing (0.2% of bytes, largest step 39 of 255).
- A 12-minute soak, cycling these pages and the dashboard, gave no GPU resets or
  kernel messages.

Before [#177](https://github.com/The1TrueJoe/openHC/pull/177) the EA ran WebKit's
libwpe API on our own `wpebackend-pvr` and the Cedarview DDK, presenting through
the DDK's framebuffer WSEGL. That path blitted the whole surface on every swap
and topped out at about 29 fps at 720x480, whatever was drawn (see
[The impossible GPU](/log/the-impossible-gpu/)). WPE Platform on ce5300-drm
presents 2.7 times the pixels at 60 fps with no copy, and its dark mode is
WebKit's own (`WPE_SETTING_DARK_MODE`), so the WebKit patches that path needed
are gone.

`ce5300-drm` has no vblank interrupt yet, so it completes each page flip at once.
WebKit still paces animation to the mode's 60 Hz, but flips aren't synchronized
to the scanout.

## simpledrm: the 720x480 fallback

CEFDK leaves the display pipe enabled with a 720x480 timing scanning ARGB8888 out
of `0x7fc00000`. The board device tree describes that buffer to
`simple-framebuffer` (a `/chosen/framebuffer` node), and simpledrm drives it until
`ce5300-drm` takes over. With `ce5300_drm.takeover=0`, simpledrm keeps the
display. **simpledrm has no modeset path by design**: it offers that buffer as one
fixed 720x480 mode, and every frame shown is a CPU copy of its damaged area into
it. kmscube runs at about 100 fps there, and at full speed about a quarter of the
CPU goes into that copy.

## Keyboards and mice

The on-panel UI takes USB keyboards and mice, plugged in directly or through a
hub (the `usb-input` feature brings the kernel side: evdev, usbhid, hid-generic).
WebKit's DRM display reads them through libinput, as on the HC-800. The layout is
US unless `XKB_DEFAULT_LAYOUT` says otherwise.

`ce5300-drm` has only a primary plane, no cursor plane, so the page draws the
cursor itself: `webview` injects a small script that keeps a click-through
element under the pointer. It shows a hand over links and an I-beam over text
fields, and hides while you type or after a few idle seconds. `WEBVIEW_CURSOR=0` turns it off for a touch-only panel. The HC-800
uses the same cursor.

## The constraint that actually decides the UI: RAM

Measured on the live EA3: **186 MB**. That's very likely below what a modern
browser engine needs, it is multi-process, with a UI process and a web process
each carrying its own heap.

Except the memory is there. CEFDK's e820 map:

```
[mem 0x00100000-0x0c7fffff]  System RAM        <- 200 MB
[mem 0x0c800000-0x7fffffff]  device reserved   <- 1.8 GB
```

The board has 2 GB fitted. Linux gets the first 200 MB; the rest is carved out for
the Intel CE media stack that openHC never loads. The reference design for this
SoC is a set-top box, and a controller running a launcher isn't one.

**Evidence it's real, idle DRAM and not merely address space:**

| Check | Result |
|---|---|
| `/proc/iomem` claims inside the 1.8 GB | exactly one: the framebuffer at `0x7fc00000` (then `ce5300-fb`, now simplefb from the board DTB) |
| does DRAM exist at the top of the range? | yes: simplefb draws through it and the panel shows it |
| write test at `0x40000000` (1 GB) | `0xa5a5a5a5` and `0x5a5a5a5a` both read back; original restored |
| aliasing into low memory? | no: neighbour word undisturbed, low addresses read different values |
| has anything written it since boot? | no: much of it still holds CEFDK's address-walking test pattern |

`memmap=1024M@0x10000000` takes 1 GB starting at 256 MB and stops well short of
the framebuffer, which would put the box at ~1.2 GB.

:::danger[Written out, deliberately not enabled]
If any of the reclaimed range is live after all, **the kernel doesn't warn, it
corrupts and panics**, and this board's only recovery is the factory-restore
button and the CEFDK shell. Switch it on with a serial console attached and widen
in stages. It's also specific to the EA3 v2 measured here; a `memmap=` past the
end of real DRAM isn't recoverable remotely.

Sequencing: run the workload at 186 MB first and see what happens. An
out-of-memory kill costs a reboot and is informative. Reclaiming is the step that
can strand the board.
:::

## Kexec out of a GPU kernel breaks the next one

Everything in this section was measured with the DDK's `pvrsrvkm`. It hasn't
been measured again with `powervr_sgx`, so the rule below still stands.

Once `pvrsrvkm` had bound the SGX (01:02.0), **a kexec out of that kernel leaves
the next kernel broken**, every time. Measured on an EA1, 2026-10-26:

- **Legacy-block reads run one behind.** Reads of the HPET (`0xfed00000`) and
  IOAPIC (`0xfec00000`) return the *previous* read's value. The HPET looks frozen
  (`clocksource: Watchdog hpet interval: 0ns`), the TSC is marked unstable,
  timers die, and interrupts are misrouted.
- **DMA is dead.** SDHCI times out waiting for its ADMA interrupt. e1000 reports
  `Detected Tx Unit Hang` with TDH stuck at 0. EHCI gets -110.

It doesn't depend on the incoming kernel or initrd. MTRRs and PAT are identical
on both sides, and there is no DMAR table. A second kexec on its own is fine:
bootstrap → kexec'd bootstrap → fat kernel boots clean. What matters is whether
the SGX driver probed in the *outgoing* kernel. With it blacklisted
(`initcall_blacklist=PVRSRVDrmInit`), the same kexec is clean.

**The normal boot is not affected.** The bootstrap kernel that `S00kexec` runs
from never binds the GPU, so its hand-off to the fat kernel is clean.

### GPU idle: fixed by holding the core in reset

After a **cold** boot where nothing rendered, unbinding `pvrsrvkm` and then
writing `EUR_CR_SOFT_RESET` (`0x80`) = `0x3f` holds BIF, DPM, TA, USE, ISP and
TSP in reset. The next kernel then comes up healthy. This was confirmed on two
different fat kernels.

The fat kernel does it by itself (#90):
`board/ea/common/kernel/drivers/gpu/ce5300-sgx-quiesce.c` registers a syscore
`.shutdown`. It runs after every driver's `.shutdown`, so it comes after the GPU
driver's own. It writes the reset only if a driver is still bound to the SGX.
The next driver probe releases the reset itself.

### GPU used: not recoverable without a power-cycle

Once the GPU has rendered, nothing tried brings back a clean kexec. That includes
the panel web view or any GL client, and probably the DDK's services init at
boot (`S60sgx`, retired). That last case wasn't measured separately.
None of these fixed it:

- unbinding the driver, plus the soft reset (PCI bus master was already off,
  command register `0x0002`);
- restoring every safely accessible register to its power-on value: events
  cleared, `BIF_CTRL` `0xff00` (MMU bypass), `CLKGATECTL` 0. That made it
  *worse*, with garbled reads on PCI bus 1 on top.

| SGX register | power-on (bootstrap kernel) | after rendering |
|---|---|---|
| `CLKGATECTL` (`0x0`) | 0 | `0xa6aa` |
| `CLKGATESTATUS` (`0x8`) | 0 | `0x20` |
| `EVENT_STATUS` (`0x12c`) | 0 | `0xa0004000` |
| `HOST_ENABLE` (`0x130`) | 0 | `0x4000` |
| `BIF_CTRL` (`0xc00`) | `0xff00` | 0 |

**A warm reboot through CEFDK doesn't clear it either.** The SGX keeps the used
state across the reset, and a kexec from the kernel that boots next still breaks.
Only a power-cycle clears it. Whatever state remains lies beyond the registers
that are safe to touch.

:::danger[Reading the wrong SGX register wedges the bus]
On an SGX that isn't clocked or initialised, reading `EUR_CR_USE_CODE_BASE_0`
(`0xa0c`) **hangs the whole box** and needs a power-cycle. Registers safe to
access in any state, as measured: `0x0`, `0x8`, `0x80`, `0x12c`, `0x130` and
`0xc00`. Probe only those.
:::

### The rule

**The product never kexecs out of the real kernel** (#90).

- `restore stock` stages its one-shot flag and **reboots**. Early in the next
  boot, `S00kexec` on the bootstrap kernel, which never touched the GPU, hands
  off to the real kernel with p1's boot-init as its RAM disk, and boot-init
  restores from there.
- `restore recovery-kexec` **refuses** while a driver is bound to
  `0000:01:02.0`.
- The flasher's `kexec` command is a developer tool, and the same limit applies
  to it.

**To RAM-test a kernel on an EA,** start from a box that has been power-cycled
since the GPU last rendered. Three ways to set that up:

- **Works on the EA3 (measured 2026-11-02, 2 of 2):** kexec at the very start of
  boot, from the bootstrap kernel, before any service has run. Put a one-shot
  script that sorts just before `S00kexec` (`/etc/init.d/S00aramboot`) on p1. It
  deletes itself, then runs `kexec -l` with the kernel, the rootfs as `--initrd`
  and `ohc.ramboot=1`. A hang recovers with a power-cycle, because the script is
  already gone.
- **Failed on the EA3, GPU never used, same image and initrd (each 1 of 1):**
  a kexec from a running system. That covers the fat kernel after unbind and
  soft reset, the fat kernel with `PVRSRVDrmInit` blacklisted, and the bootstrap
  kernel with `pvrsrvkm` never loaded, each after its services had run. So on the
  EA3 the GPU isn't the only thing that breaks the hand-off. All three showed
  the HPET symptom; EHCI `-110` was seen on the last two.
- **Proven on the EA1 with `pvrsrvkm`:** keep the outgoing kernel from binding
  the GPU at all, with `initcall_blacklist=` of the driver's init in
  `OHC_KEXEC_CMDLINE_EXTRA` in `board.env`, then power-cycle.

If a kexec'd kernel shows the HPET or DMA symptoms above, the fault is the
hand-off, not the kernel under test.
