#!/bin/sh
# openHC CA-1 RAM installer: /init of the initramfs ohc-flash builds from the
# release's own rootfs.tar (core::ca1::installer_cpio). It mounts nothing from
# the eMMC, so p2 is a plain block device the flasher writes over SSH; then the
# flasher reboots it. ohc-install.env (written beside this) carries the address
# the box had, so it comes back where the flasher is waiting.
/bin/busybox mkdir -p /proc /sys /dev /tmp /var/run /etc/dropbear /usr/bin /usr/sbin /sbin
/bin/busybox mount -t proc proc /proc
/bin/busybox --install -s
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
mkdir -p /dev/pts && mount -t devpts devpts /dev/pts
. /etc/ohc-install.env

ifconfig lo 127.0.0.1 up
ifconfig eth0 up
# Ask for the address the box had; if no lease comes, take it statically.
if ! udhcpc -i eth0 -n -q -t 10 -T 3 ${IP:+-r $IP} -s /etc/udhcpc.script; then
    [ -n "$IP" ] && ifconfig eth0 "$IP" netmask "${MASK:-255.255.255.0}" \
        && { [ -z "$GW" ] || route add default gw "$GW"; }
fi
echo "openHC installer: $(ifconfig eth0 | sed -n 's/.*inet addr:\([0-9.]*\).*/\1/p'), waiting for ohc-flash"
dropbear -R -p 22
# Nobody came (no network, wrong address): back to the boot the box had. U-Boot's
# `script` is boot.scr again already, so a plain reboot gets there.
( sleep 600; [ -e /tmp/ohc-stage2 ] || reboot -f ) &
while :; do sleep 3600; done
