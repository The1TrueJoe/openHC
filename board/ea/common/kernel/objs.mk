# Kernel Makefiles that openHC's own drivers must be registered in.
#   <Makefile path relative to the kernel tree>|<obj line to append>
# Consumed by OHC_KERNEL_MIRROR_HOOK in board/external.mk. Append-only and
# idempotent: the hook skips any line whose object is already present.
#
# These are plain `obj-y`, not `obj-$(CONFIG_FOO)`, on purpose. A CONFIG symbol
# only exists if something declares it in a Kconfig file, and these drivers are
# copied in rather than patched in — there is no Kconfig hunk to declare one.
# Writing obj-$(CONFIG_PWM_CE5300) here would expand to nothing and the driver
# would silently not build, which is exactly how CONFIG_PWM_CE5300=y sat in
# common.fragment doing nothing. Gate a driver by putting it behind a feature's
# .fragment + a real upstream symbol, not by inventing one.
#
# Board DESCRIPTION is not here: the switch, codec, LEDs, reset lines, LM75 and
# framebuffer are nodes in arch/x86/boot/dts/ (linked in by BUILTIN_DTB). Only
# drivers for the SoC's own PCI functions belong in this table.
drivers/gpio/Makefile|obj-y += gpio-intelce.o
drivers/pwm/Makefile|obj-y += pwm-ce5300.o
# Boot SPI-NOR controller: the boot flash is NOT on the pxa2xx SSP (8086:2e6a,
# the general-purpose SPI the switch rides). It is on a DEDICATED block, PCI
# 01:17.0 "FLASH memory [0501]" 8086:08a0, which has no mainline driver. This is
# a spi-mem port of Intel's out-of-tree ce5xx_spi_flash; it registers the master
# with its DTB node, whose flash@0 child (ce5300.dtsi) in-tree spi-nor binds, so
# openHC gets /dev/mtd0 -- what a software stock-restore and an in-place
# autoscript rewrite need. Unconditional; the flash is always present.
drivers/spi/Makefile|obj-y += spi-ea-ce5xx.o
# SGX545 handoff quiesce: holds the GPU in soft reset at kexec/reboot once a
# driver has bound it, or the next kernel's HPET/IOAPIC reads and DMA break (see
# the file). drivers/gpu/ is always descended (obj-y += host1x/ drm/ vga/), so
# this is built in whether DRM is =y (real kernel) or =m (bootstrap).
drivers/gpu/Makefile|obj-y += ce5300-sgx-quiesce.o

# --- audio (ASoC lives outside drivers/; the hook mirrors sound/ too) ---
# The codec goes in the existing codecs/ dir. The CE5300 I2S platform driver gets
# its own directory, so sound/soc/Makefile is told to descend into it.
# obj-m, not obj-y: the SoC core and these drivers are built as modules so the
# ea3 bzImage stays inside CEFDK's bootlinux window — udev loads them from p1 off
# their devices' modaliases (same move as the switch's b53). See
# features/audio-dsp/linux.fragment.
# ce5300/ is gated on CONFIG_SND_SOC (a real upstream symbol): sound/soc is
# descended whenever CONFIG_SND is set, which audio-hdmi turns on for boards with
# no ASoC core (the EA1), and an ungated obj-m there builds ce5300-i2s without
# snd-soc-core (modpost: devm_snd_soc_register_component undefined). codecs/ is
# already reached only through CONFIG_SND_SOC.
sound/soc/codecs/Makefile|obj-m += adau1451-c4.o
sound/soc/Makefile|obj-$(CONFIG_SND_SOC) += ce5300/
# EA-5 audio FPGA + its card (features/audio-fpga).
sound/soc/Makefile|obj-$(CONFIG_SND_SOC) += control4/
# HDMI audio is the HDMI transmitter's own DMA, not the I2S block, and is a plain
# ALSA card rather than ASoC, so it sits in sound/x86 (descended whenever
# CONFIG_SND is set). Every EA has HDMI; features/audio-hdmi turns ALSA on. It is
# a child of the transmitter's bridge driver (drivers/gpu/drm/ce5300/ce5300-hdmi,
# built into the real kernel) and takes no symbols from it, so the bootstrap
# build's module loads into the real kernel.
sound/x86/Makefile|obj-m += ce5300-hdmi-audio.o

# --- GPU: PowerVR SGX545 (the powervr_sgx submodule's drm/powervr_sgx) ---
# Copied to drivers/gpu/drm/powervr_sgx by OHC_KERNEL_DRIVER_REPOS (external.mk);
# its own Kconfig symbol gates it (features/sgx/linux.fragment).
drivers/gpu/drm/Kconfig|source "drivers/gpu/drm/powervr_sgx/Kconfig"
drivers/gpu/drm/Makefile|obj-$(CONFIG_DRM_POWERVR_SGX) += powervr_sgx/

# --- display: CE5300 VDC + HDMI KMS driver (drivers/gpu/drm/ce5300) ---
# Its own Kconfig (selects the GEM DMA and KMS helpers). Built into the real
# kernel with DRM (real-kernel.fragment); inert unless takeover is set.
drivers/gpu/drm/Kconfig|source "drivers/gpu/drm/ce5300/Kconfig"
drivers/gpu/drm/Makefile|obj-$(CONFIG_DRM_CE5300) += ce5300/

# --- fan: iio-fan (the iio-fan submodule), a fan whose speed is an IIO channel ---
# Copied to drivers/hwmon/iio-fan by OHC_KERNEL_DRIVER_REPOS; its own Kconfig
# symbol gates it (ea3-v2's linux.fragment).
drivers/hwmon/Kconfig|source "drivers/hwmon/iio-fan/Kconfig"
drivers/hwmon/Makefile|obj-$(CONFIG_SENSORS_IIO_FAN) += iio-fan/

# --- fan: LTC1695 SMBus fan controller (i2c-0 @ 0x74 on EA-5 v1) ---
# Dedicated Kconfig so only boards selecting CONFIG_SENSORS_LTC1695 pay the bytes.
drivers/hwmon/Kconfig|source "drivers/hwmon/ltc1695/Kconfig"
drivers/hwmon/Makefile|obj-$(CONFIG_SENSORS_LTC1695) += ltc1695/
