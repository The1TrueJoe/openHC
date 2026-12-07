---
title: The impossible GPU
topic: Graphics
summary: Nobody had ever written a free driver for PowerVR Series5. We wrote one — kernel driver, microkernel and GL compiler, no vendor binary anywhere.
description: "From a shimmed vendor blob to an open SGX545 stack: the kernel driver, the open microkernel, and a Mesa gallium driver with a NIR to USSE compiler."
sidebar:
  order: 9
  label: The impossible GPU
---

The EA family has a PowerVR SGX545 inside its CE5310. The received wisdom about
PowerVR Series5 is unambiguous and, for a long time, was correct. Nobody had ever
produced a working free driver. Several serious attempts died. The mainline
`powervr` driver that landed in 6.8 is Rogue-only, Series6 and later. It does not
cover SGX.

So a mainline kernel on these boards loses video. That was the settled position,
and it is why openHC was headless on every board for most of a year.

It is no longer true. The EA now runs a fully open graphics stack: a new DRM
kernel driver, an open microkernel written in the GPU's own instruction set, and
a Mesa gallium driver with a NIR to USSE compiler. No Intel or Imagination code
runs on the box.

Getting there took two attempts. The first one worked and was a dead end.

## The thing nobody had looked for

The same GPU core went into Intel's Cedarview chipsets as the GMA 3600/3650. For
Cedarview, Intel published the complete GPL `services4`/`srvkm` kernel source. It
is still sitting in the Ubuntu archive:

```
old-releases.ubuntu.com/ubuntu/pool/multiverse/c/cedarview-drm-drivers/
```

The `orig` tarball ships the directory skeleton empty. The source is in a 3.47 MB
quilt patch. Apply the series and you get 51 `.c` files and 93 headers, 78,349
lines, GPL v2, "Copyright (C) Imagination Technologies Ltd.", in the exact
directory layout named in the build paths embedded in our own stock
`pvrsrvkm.ko`.

Including `hwdefs/sgx545defs.h`. 62 KB of SGX545 register definitions. The
programmer's reference everyone assumed had never been published. Intel published
it, machine-readable, under GPL, in 2012. It had been sitting in a multiverse
pool directory for thirteen years.

Three checks before believing it.

**The core revision matches.** `sgxerrata.h` enumerates SGX545 revisions. Our EA3
reports `1014`. Cedarview builds for `10131`. Both carry the identical erratum
set: one workaround, `FIX_HW_BRN_SAMPLE_CACHE`. Rebuilding for our silicon
changes one `-D`.

**The trees are the same tree.** Our stock `pvrsrvkm.ko` is not stripped and
embeds source paths. It was compiled from 43 files. 40 of the 43 are in Intel's
tree. The three missing ones are a debug refcount wrapper, a mutex wrapper, and
Android explicit fencing that the 1.7 userspace never calls.

**The build path is self-contained.** Of 17 locally-included headers absent from
the tree, all 17 are unreachable in an SGX545 build. Other cores behind
`#if defined(SGXnnn)`. Video-decode bridges behind their own options.
Kernel-supplied headers.

Control4's driver is a stock Imagination DDK tree with an Intel CE system-config
layer. Intel published the equivalent tree five DDK minor versions earlier with
the SGX545 definitions intact.

## Attempt one: wear the vendor's stack

The fast route was obvious. Port Intel's GPL kernel driver to a modern kernel,
run Cedarview's i386 userspace blobs under IA32 compat, and let Imagination's
shader compiler do the hard part.

The expected wall was firmware. PowerVR parts run an EDM — Event Driven
Microkernel — on the GPU itself, and a driver that has to contain, sign or
synthesize firmware is a much harder problem.

Measured on our own `libsrv_init.so`: the microkernel lives in userspace and it
is not signed. A 9.8 KB `.text` with one exported symbol. A 54 KB `.rodata` that
opens with the microkernel's config-key table — `MaxEDMTasks`,
`DisableClockGating`, `USETmpRegCount`, `YUVCoef00` — and ends in 8-byte-aligned
USSE machine words. Cedarview's equivalent is the same size class, and 34% of its
32-byte windows appear verbatim in ours. Same microkernel, two builds.

A kernel driver never has to hold firmware. It only has to accept the upload. The
gate that would have killed this was not a gate.

The DDK's actual DRM usage turned out to be 479 lines: DRM as a named device node
plus five vendor ioctls. That got rewritten against mainline DRM. 43 files plus
one shim, rather than Cedarview's vendored 558-file Linux 3.2 DRM subtree. The
3.2 to 7.1 API surface was small and enumerable — removed macros, signature churn
in `get_user_pages` and `access_ok`, renames, and four structural items: procfs,
timers, five-level page tables, and the page-table walk.

Then:

```
GL_VENDOR   : Imagination Technologies
GL_RENDERER : PowerVR SGX 545
GL_VERSION  : OpenGL ES 2.0 build 1.7@862890

  compile shaders (USSE compiler)       ok
  link program                          ok
  draw a triangle                       ok
  read back the centre pixel            rgba(0,255,0,255) -- the shader's green
  eglSwapBuffers (to the panel)         ok
```

Blue background, green triangle, on the panel.

Four bugs stood between "the module builds" and that, and none was findable
without hardware:

| # | Bug | Symptom |
|---|---|---|
| 1 | fops missing `FOP_UNSIGNED_OFFSET` | userspace could never `open()` the DRM node |
| 2 | bus id hardcoded to Cedarview's `0000:00:02.0` **inside the blob** | `drmOpen` returned −1, no ioctl issued, empty dmesg |
| 3 | the DDK's core-rev exception loop counts pairs but indexes elements | our exception was never compared |
| 4 | fbdev PFN check assumes `remap_pfn_range` semantics | blocked every GLES surface |

Bug 1 is the instructive one. Since 6.12, `drm_open_helper()` requires the file
operations to declare `FOP_UNSIGNED_OFFSET`, because DRM passes the mmap offset
through as an unsigned token rather than a signed file position, and `PVRMMap`
keys its lookup on exactly that. `DRM_GEM_FOPS` sets the flag for GEM drivers.
Ours was hand-rolled, because the driver owns no GEM objects. The module builds,
loads, binds and registers `card0` perfectly well without it. Only `open()`
fails.

Bug 2 is the one to remember when reusing vendor blobs. `libsrv_um` calls
`drmOpen(NULL, "pci:0000:00:02.0")` — Cedarview's address. Because the *name*
argument is NULL, libdrm has no fallback to reach. The open fails, no ioctl is
issued, dmesg is empty. Without the shim every GLES program dies at
startup with an empty log. The shim went in through `/etc/ld.so.preload`, because a browser engine
renders in a separate process and that is the process that needs it.

There was also an insight no amount of reading would have produced.
`SGX_CORE_REV` has to follow the microkernel rather than the silicon, because it
selects the shared interface struct layout.

## Why that was a dead end

It worked. It also could not go anywhere.

The userspace was 32-bit i386 under IA32 compat, so the whole box stayed 32-bit
to keep it. The GL was ES 2.0 and nothing more — no desktop GL, no Xorg, no
glamor. Every frame went through the DDK's framebuffer WSEGL, which blitted the
entire surface on every swap. The benchmark is a diagnosis. At 720x480:

| layers | opaque | blended | textured |
|---|---|---|---|
| 1 | 30.3 fps | 28.8 | 28.8 |
| 2 | 28.8 | 28.8 | 28.8 |
| 8 | 28.8 | 28.8 | 28.8 |

Flat. Eight layers of full-screen blended compositing cost exactly what one does.
Fill rate is nowhere near the limit. The ~29 fps ceiling is a fixed per-frame
cost in the present path, and `eglSwapInterval(0)` is accepted and changes
nothing, so it is not vsync. The GPU was massively over-provisioned for a
launcher UI and we were throwing it away on a blit.

And none of it could ever be upstreamed, redistributed, or fixed. The interesting
half was a binary.

## Attempt two: write the whole thing

The folklore said a free Series5 driver was multiple person-years and had
defeated every group since 2011. The folklore was right about the size and wrong
about the conclusion.

The stack is now three programs, all ours:

```
  mesa/      sgx gallium driver      MIT   OpenGL 2.1, GLES 2.0, EGL, GBM, GLX, DRI3
                                           NIR -> USSE compiler
  ukernel/   open microkernel        MIT   USSE assembly, built with our assembler
  drm/       powervr_sgx             GPL   GEM, VM, drm_sched queue, runtime PM,
                                           devcoredump
```

The kernel driver was written from scratch. It is render-only, at
`/dev/dri/renderD128`. The display is a separate device — `ce5300-drm` on the
CE5300, `gma500` on Cedarview — and Mesa's kmsro pairs them. A frame is allocated
as a display dumb buffer and imported into the SGX through PRIME. Nothing is
copied.

The SGX is the one block on this SoC with no device-tree node. Every other
peripheral needs DT glue to name its clocks, its pins or its driver. The GPU is a
plain PCI device at `01:02.0` that binds by ID.

## The part that was actually hard

The instruction set.

USSE is undocumented. Imagination never published it. The shader compiler in the
DDK is the piece nobody had ever reimplemented, and a gallium driver is nothing
without one.

It got derived. `docs/ISA.md` is now a full description of the SGX545's 64-bit
USSE instruction word, built four ways:

- **oracle** — encode through the vendor's shader assembler as a black box and
  decode the words. The sweeps encode every field value of every form, about
  20,000 outputs, and require each word to decode with no unexplained bit and to
  re-encode from its own text.
- **corpus** — compile one-feature GLSL shaders with the DDK and diff what
  toggling the feature changes. 5045 instructions logged from real compiles on a
  CE5300 board.
- **hardware** — hand-assemble a fragment program that moves its result to `o0`.
  The PBE stores `o0` unchanged. One pixel of the back buffer is now a 32-bit
  register you can read.
- **capture** — parse the vendor driver's finalized programs and state out of GPU
  memory.

Every fact on the page carries the tag that establishes it. A fact established
only by reading disassembly is marked and may not be shipped against until
hardware, corpus or oracle evidence backs it.

That tagging is the licence. The work is split into two roles, and a session is
assigned one of them.

The **spec side** may read decompiles, disassembly, traces and the DDK binaries.
It writes `docs/` in its own words. It never writes shipping code.

The **implementation side** reads `docs/`, public Linux and Mesa source, and
public specifications. It never opens a decompiler, a listing, or any table built
while reading proprietary code. When the docs are wrong it files against the
docs.

Validation is black box. The implementation's instruction words, frames and
register writes get compared against the oracle. "Word 3 differs, see ISA.md
§4.2" goes back across the wall. The oracle's table does not.

The compiler's encoder was written from `docs/ISA.md` alone, by a session that
had never seen the decoder scripts or the decompiles. Its output is byte-identical
to the old generated encoder's across the entire corpus. The generated encoder
was then deleted.

The microkernel got the same treatment, with an offline emulator standing in for
hardware: replay a captured frame against a model of device memory and the core
registers, run the reference firmware through it black box, then run ours, then
require the register accesses, memory stores and sync writes to match phase by
phase.

## Where it is

```
dEQP-GLES2   16,587 pass, 129 fail, 0 hangs, 0 resets
             (same Mesa on Intel's kernel driver and microkernel: 16,566 pass)
```

No test is worse on our kernel driver and our microkernel than on Intel's.

Xorg runs — modesetting with glamor — and so does Xfce, Firefox, glxgears and
glmark2. A GPU hang in one program is recovered without taking the desktop down.
Minecraft 1.7.10 runs in its world for fifteen minutes with no recovery. On
Cedarview hardware, where testers have it, the microkernel starts and draws
frames on revision 1.0.13.

The box is 64-bit now. The web view is WPE WebKit's DRM platform on Mesa, the
same stack the HC-800 runs. At 1280x720 a page of CSS transforms holds 61.5 fps
for about a tenth of a core, which is 2.7 times the pixels of the old path at
twice the frame rate with no copy anywhere.

The largest known gap is the parameter-buffer out-of-memory path. A 16 MiB buffer
keeps real workloads clear of it.

## What it costs

1.25 MB of the boot window, taking an image from 64.6% to 80.1% of CEFDK's copy
ceiling. Almost none of that is the driver. The build compiles 41 objects for the
driver and 417 for DRM core — atomic modeset, DP/MST, HDCP, DSC, EDID, bridge and
panel helpers — none of which the driver calls.

It is not trimmable from a defconfig. `CONFIG_DRM=y` defaults `DRM_BRIDGE` and
`DRM_PANEL` on, and those select helper libraries with no prompt. A fragment
trying to unset them is silently ignored. I tried it. The image came back
byte-identical. Reclaiming the space needs a kernel patch.

## The ceiling that has nothing to do with the GPU

The intended use is a browser-based launcher, and there the blocker is memory.
Measured on the live EA3: 186 MB.

That is very likely below what a modern engine needs, since it is multi-process
with a UI process and a web process each carrying its own heap.

Except the memory is there. CEFDK's e820 map gives Linux the first 200 MB and
reserves 1.8 GB for the Intel CE media stack that openHC never loads. It is
genuinely idle DRAM rather than address space, verified by writing test patterns
at 1 GB and reading them back, checking for aliasing into low memory, and finding
much of the range still holding CEFDK's own boot-time address-walking pattern.

A `memmap=` argument reclaims it. It is written out, commented, and deliberately
not enabled. If any of that range is live after all the kernel does not warn — it
corrupts and panics, and this board's only recovery is the factory-restore button
and the bootloader shell. It should be switched on with a serial console
attached, and widened in stages.

Same principle as everywhere else here. Try the cheap thing first. An
out-of-memory kill costs a reboot. A bad `memmap=` past the end of real DRAM is
not recoverable remotely.

The driver lives at [powervr_sgx](https://github.com/The1TrueJoe/powervr_sgx) and
is built for Debian as well as for openHC. The current state on the EA is on the
[graphics page](/ea/graphics/).
