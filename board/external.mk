# Buildroot packages live in <repo>/packages/, alongside the Rust workspace —
# BR2_EXTERNAL_OPENHC_PATH points at board/, so reach up one level.
include $(sort $(wildcard $(BR2_EXTERNAL_OPENHC_PATH)/../packages/*/*.mk))
#
# ...and every package that lives WITH A BOARD instead. These globs cover
# board/<board>/packages/ (hc800 — ths8200, that DAC is HC-800 silicon) AND
# board/<family>/<member>/packages/ (board/ea/common — the CE5300 SGX/WPE
# stack), picked up without naming each one. The second glob is the family
# nesting: EA boards live at board/ea/<member>, one level deeper than a
# top-level board, so a single-* glob would miss every EA silicon package.
#
# The split: `packages/` at the repo root holds everything SHARED across boards —
# the Rust service daemons AND the board-agnostic Buildroot packages (figlet,
# splash, librespot). Anything that is BOARD SILICON belongs with
# the board tree that owns it, and lands here.
include $(sort $(wildcard $(BR2_EXTERNAL_OPENHC_PATH)/*/packages/*/*.mk))
include $(sort $(wildcard $(BR2_EXTERNAL_OPENHC_PATH)/*/*/packages/*/*.mk))
#
# ...and firmware that is BUILT into the image from source kept in the board's
# firmware/ tree (board/ea/common/firmware/dsp/adau1451 — the EA3 DSP's
# parameter file, generated from its profile). It is not a package of its own:
# the folder holds the source, the generator and this build rule together.
include $(sort $(wildcard $(BR2_EXTERNAL_OPENHC_PATH)/*/*/firmware/*/*/*.mk))
# ...and firmware shared by every board with the part, a level up
# (board/common/firmware/io-mcu, the IO microcontroller's).
include $(sort $(wildcard $(BR2_EXTERNAL_OPENHC_PATH)/*/firmware/*/*.mk))

# ── ffmpeg: no libv4l2 ─────────────────────────────────────────────────────
#
# The iomcu feature brings libv4l for ir-ctl, and Buildroot's ffmpeg turns on
# --enable-libv4l2 whenever libv4l is present. On musl that does not build:
# libavdevice/v4l2.c stores v4l2_ioctl (unsigned long request) where musl's
# ioctl (int request) goes, and GCC rejects the incompatible function pointer
# (seen on the hc800). ffmpeg's V4L2 device works on plain ioctls without it,
# and nothing here captures video, so switch it back off. Appended here, after
# package/ffmpeg/ffmpeg.mk, and read when its configure step runs, so this last
# word wins.
FFMPEG_CONF_OPTS += --disable-libv4l2

# ── mesa3d: the sgx gallium driver (powervr_sgx) ───────────────────────────
#
# powervr_sgx's mesa/ is an overlay on the Mesa release Buildroot already
# builds (mesa/VERSION; checked below): its patches, then its src/ tree and the
# uAPI header, as its mesa/build.sh does. Read after package/mesa3d/mesa3d.mk,
# and MESA3D_CONF_OPTS expands MESA3D_GALLIUM_DRIVERS-y only when configure runs.
# build/build.sh re-extracts mesa3d when the overlay changes.
ifeq ($(BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_SGX),y)
MESA3D_SGX_DIR = $(BR2_EXTERNAL_OPENHC_PATH)/ea/common/powervr_sgx
MESA3D_GALLIUM_DRIVERS-y += sgx
define MESA3D_SGX_OVERLAY
	grep -qx 'MESA_VERSION=$(MESA3D_VERSION)' $(MESA3D_SGX_DIR)/mesa/VERSION || \
		{ echo "mesa3d $(MESA3D_VERSION) is not the release powervr_sgx overlays" >&2; exit 1; }
	for p in $(MESA3D_SGX_DIR)/mesa/patches/*.patch $(MESA3D_SGX_DIR)/mesa/patches/local/*.patch; do \
		echo "openHC: mesa3d: $${p##*/mesa/}"; \
		patch -d $(@D) -p1 --batch --forward < $$p || exit 1; \
	done
	(cd $(MESA3D_SGX_DIR)/mesa/src && tar cf - .) | (cd $(@D)/src && tar xf -)
	cp $(MESA3D_SGX_DIR)/drm/powervr_sgx/include/uapi/drm/powervr_sgx_drm.h $(@D)/include/drm-uapi/
	rm -rf $(@D)/src/sgx/kmd_stream $(@D)/src/gallium/winsys/sgx/drm/powervr_sgx_kmd_stream.h
endef
MESA3D_POST_PATCH_HOOKS += MESA3D_SGX_OVERLAY
endif

# ── openHC's own kernel drivers: copied in, not patched in ─────────────────
#
# board/ea/common/kernel/drivers/ mirrors the kernel's drivers/ subtree, so a file at
# video/fbdev/foo.c lands at $(LINUX_DIR)/drivers/video/fbdev/foo.c, and
# drivers/objs.mk says which kernel Makefile each one is registered in.
#
# This is strictly better than carrying a driver inside a .patch: the source
# stays a normal .c file you can edit, grep and compile-check, and there are no
# context lines to go stale on a kernel bump. Patches remain the only option for
# CHANGING existing upstream files — you cannot express an edit as a copy — so
# 0001 (i2c-pxa-pci) and 0022-0024 (e1000 phylink) stay patches and everything that
# is merely a NEW file lives here instead.
#
# This hook also replaced three near-identical per-driver hooks (SPI/GPIO/LED)
# that each appended one obj-y line. objs.mk is the table those became.
#
# The mirror covers more than drivers/ now: ASoC lives in sound/, which is not
# under drivers/, so the hook walks a list of kernel subtrees instead of a single
# hardcoded one. objs.mk needs no change for this — its left-hand column was
# always a full kernel-relative Makefile path.
# board/ea/common/kernel/ is a MIRROR OF THE KERNEL SOURCE TREE: a file at
# kernel/sound/soc/ce5300/foo.c lands at $(LINUX_DIR)/sound/soc/ce5300/foo.c.
# That is why sound/ sits BESIDE drivers/ rather than under it — the kernel has
# them as siblings, and the mirror has to match or the paths stop being obvious.
# The `kernel/` parent exists so the two are visibly a mirror instead of two
# bare directories that look like peers of packages/ and firmware/.
#
# objs.mk lives at the TOP of the mirror, not inside drivers/, because it
# registers entries in both subtrees — it always had a
# `sound/soc/codecs/Makefile|...` line while sitting in drivers/, which was the
# giveaway that it belonged one level up.
# A mirror is a directory holding kernel-source subtrees plus the objs.mk that
# registers them. There are two, and ONE hook walks both — the difference
# between them is which list they are in, not a second copy of the loop. (This
# file already collapsed three near-identical per-driver hooks into one once;
# a fourth pasted copy is how that happens again.)
#
#   common/kernel     every board. Not tied to any SoC.
#   ea/common/kernel  EA FAMILY ONLY. Everything in it is Intel CE5300 silicon
#                     and is registered obj-y, so on another board it is at best
#                     dead weight in the kernel and at worst a link failure —
#                     which is what it was: hc800 died at `LD vmlinux` on the
#                     ASoC machine drivers, because it uses SND_HDA_INTEL and
#                     defines no CONFIG_SND_SOC. Gating by list membership keeps
#                     that explicit and greppable.
#                     BR2_OHC_EA_KERNEL_DRIVERS is set by ea/common/common_defconfig
#                     and by nothing else.
#
# arch/ carries the EA family's shared .dtsi files (arch/x86/boot/dts/, linked
# in by common/patches/linux/0015's BUILTIN_DTB), so .dts/.dtsi are
# mirrored too. include/ carries dt-bindings headers those files use.
OHC_KERNEL_SUBTREES = arch drivers include sound
# NOT unconditional, despite living under common/. The only thing in that mirror
# is the IO-MCU gpiochip driver, and two boards have no IO microcontroller —
# mirroring it there cost them a vmlinux link failure on rc-core. See
# BR2_OHC_IOMCU_KERNEL_DRIVER in board/Config.in.
OHC_KERNEL_MIRRORS =
ifeq ($(BR2_OHC_IOMCU_KERNEL_DRIVER),y)
OHC_KERNEL_MIRRORS += $(BR2_EXTERNAL_OPENHC_PATH)/common/kernel
endif
ifeq ($(BR2_OHC_EA_KERNEL_DRIVERS),y)
OHC_KERNEL_MIRRORS += $(BR2_EXTERNAL_OPENHC_PATH)/ea/common/kernel
endif
ifeq ($(BR2_OHC_IOXV1_KERNEL_DRIVERS),y)
OHC_KERNEL_MIRRORS += $(BR2_EXTERNAL_OPENHC_PATH)/ioxv1/kernel
endif

# A driver kept in its own repository maps onto ONE kernel directory instead of
# mirroring a tree: <source dir>:<kernel dir>. powervr_sgx (the submodule at
# ea/common/powervr_sgx) holds more than the kernel driver (the Mesa driver, the
# microkernel, tools); only its drm/powervr_sgx is kernel source. iio-fan (the
# submodule at ea/common/iio-fan) is a whole hwmon driver. Their Kconfig and
# Makefile lines are registered by ea/common/kernel/objs.mk.
OHC_KERNEL_DRIVER_REPOS =
ifeq ($(BR2_OHC_EA_KERNEL_DRIVERS),y)
OHC_KERNEL_DRIVER_REPOS += $(BR2_EXTERNAL_OPENHC_PATH)/ea/common/powervr_sgx/drm/powervr_sgx:drivers/gpu/drm/powervr_sgx
OHC_KERNEL_DRIVER_REPOS += $(BR2_EXTERNAL_OPENHC_PATH)/ea/common/iio-fan:drivers/hwmon/iio-fan
endif

define OHC_KERNEL_MIRROR_HOOK
	for p in $(foreach m,$(OHC_KERNEL_MIRRORS),$(foreach t,$(OHC_KERNEL_SUBTREES),$(m)/$(t):$(t))) \
	         $(OHC_KERNEL_DRIVER_REPOS); do \
		src=$${p%%:*}; t=$${p##*:}; who=$${src##*/board/}; \
		[ -d "$$src" ] || continue; \
		( cd "$$src" && \
		  find . \( -name '*.c' -o -name '*.h' -o -name '*.dts' -o -name '*.dtsi' -o -name 'Makefile' -o -name 'Kbuild' -o -name 'Kconfig' \) | sed 's|^\./||' ) | while read -r f; do \
			install -D -m644 "$$src/$$f" "$(LINUX_DIR)/$$t/$$f"; \
			echo "openHC: installed $$t/$$f ($$who)"; \
		done; \
	done; \
	for m in $(OHC_KERNEL_MIRRORS); do \
		who=$${m##*/board/}; \
		[ -f "$$m/objs.mk" ] || continue; \
		while IFS='|' read -r mk line; do \
			case "$$mk" in ''|\#*) continue;; esac; \
			obj=$${line##*+= }; \
			if ! grep -q "$$obj" "$(LINUX_DIR)/$$mk"; then \
				echo '' >> "$(LINUX_DIR)/$$mk"; \
				echo '# openHC driver, registered by OHC_KERNEL_MIRROR_HOOK.' \
					>> "$(LINUX_DIR)/$$mk"; \
				echo "$$line" >> "$(LINUX_DIR)/$$mk"; \
				echo "openHC: appended $$obj to $$mk ($$who)"; \
			fi; \
		done < "$$m/objs.mk"; \
	done
endef
LINUX_POST_PATCH_HOOKS += OHC_KERNEL_MIRROR_HOOK

# powervr_sgx targets drm-misc-next; its compat.sh patches the installed copy
# for an older kernel (dma_fence_init without flags, DRIVER_GEM_GPUVA).
ifeq ($(BR2_OHC_EA_KERNEL_DRIVERS),y)
define OHC_POWERVR_SGX_COMPAT_HOOK
	sh $(BR2_EXTERNAL_OPENHC_PATH)/ea/common/powervr_sgx/drm/ci/compat.sh \
		$(LINUX_DIR) $(LINUX_DIR)/drivers/gpu/drm/powervr_sgx
endef
LINUX_POST_PATCH_HOOKS += OHC_POWERVR_SGX_COMPAT_HOOK
endif

# A board's own DT files (its .dts, plus the model's .dtsi for the EA family)
# live in the board folders, not a kernel mirror. Copy them next to the shared
# .dtsi files the mirror installed. BR2_OHC_BOARD_DTS is written by
# build/build.sh for the EA family and set in a standalone board's defconfig.
OHC_BOARD_DTS = $(call qstrip,$(BR2_OHC_BOARD_DTS))
ifneq ($(OHC_BOARD_DTS),)
define OHC_BOARD_DTS_HOOK
	for f in $(OHC_BOARD_DTS); do \
		install -D -m644 $(BR2_EXTERNAL_OPENHC_PATH)/$$f \
			$(LINUX_DIR)/arch/x86/boot/dts/$$(basename $$f) || exit 1; \
		echo "openHC: installed arch/x86/boot/dts/$$(basename $$f)"; \
	done
endef
LINUX_POST_PATCH_HOOKS += OHC_BOARD_DTS_HOOK
endif
