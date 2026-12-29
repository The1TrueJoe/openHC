#!/bin/sh
# ohc-kexec.sh <image|http-url|-> [dry|load] [-- extra cmdline]
# Boot an openHC uImage/zImage from the stock HC-250 OS (2.6.32, BusyBox 1.15)
# without U-Boot. RAM only: a reboot or power cycle comes back up in stock.
# "dry" loads and plans everything, prints it to dmesg and stays in stock.
# "load" loads it and stops; `echo 1 > /sys/module/ohc_kexec/parameters/go` jumps
# (the flasher runs that detached). "-" reads the image from stdin.
set -e
img=$1; shift || true
mode=1
case "$1" in dry|load) mode=$1; shift ;; esac
[ "$1" = -- ] && shift
[ -n "$img" ] || { echo "usage: $0 <image|http-url|-> [dry|load] [-- extra cmdline]" >&2; exit 2; }

ko=${KO:-$(dirname "$0")/ohc_kexec.ko}
p=/sys/module/ohc_kexec/parameters

kln=$(grep ' T kallsyms_lookup_name$' /proc/kallsyms | cut -d' ' -f1)
[ -n "$kln" ] || { echo "no kallsyms_lookup_name in /proc/kallsyms" >&2; exit 1; }
mac=$(sed -n 's/.*eth=\([0-9a-fA-F:]*\).*/\1/p' /proc/cmdline)

# max_mb: room for the image at load_addr (the audio build is ~47 MB).
[ -d $p ] || insmod "$ko" kallsyms=0x$kln max_mb=${MAX_MB:-96}
dev=/dev/ohc-kexec
if [ ! -c $dev ]; then
    mm=$(cat /sys/class/misc/ohc-kexec/dev)
    mknod $dev c ${mm%:*} ${mm#*:}
fi

# 720p forced on: the DPI bus (component, splash) runs with no HDMI monitor.
echo "console=ttyS0,115200n8 eth=$mac video=HDMI-A-1:1280x720@60 ohc.ramboot=1 $*" > $p/cmdline
case "$img" in
    http://*|ftp://*) wget -O - "$img" > $dev ;;
    -) cat > $dev ;;
    *) cat "$img" > $dev ;;
esac
dmesg | grep ohc-kexec | tail -1

# Stock clocks DISPC from the DSI PLL. Disabling its displays moves the mux
# back to the PRCM clock while the PLL still runs; past that it sticks.
if [ $mode != dry ]; then
    for e in /sys/devices/platform/omapdss/display*/enabled; do
        if [ -w "$e" ]; then echo 0 > "$e"; fi
    done
fi
[ $mode = load ] && { echo "ohc-kexec: loaded; echo 1 > $p/go jumps"; exit 0; }
[ $mode = dry ] || { echo "ohc-kexec: jumping; the console moves to the new kernel"; sync; }
echo $mode > $p/go
dmesg | grep ohc-kexec | tail -40
