#!/bin/bash
# The cases of bluecaster-emu-test that use this system's Bluetooth driver, in
# a virtual machine: for WSL, whose kernel has no Bluetooth controllers of its
# own, and for not touching this computer's.
#
#   KERNEL=<bzImage> tools/emu/hci_socket_test.sh [case ...]
#
# Without a case it runs the suites usb and hci-socket.
#
# It needs, on the machine that runs it:
#   - root, /dev/kvm and qemu-system-x86_64 (package qemu-system-x86);
#   - KERNEL, a kernel with virtio-pci, 9p and tmpfs built in, whose modules
#     (bluetooth, btusb, vhci-hcd) are in /lib/modules. The default is WSL's.
#     A distribution's kernel usually has 9p as a module: run
#     share_linux_test.sh 'usb/*' 'hci-socket/*' there;
#   - setcap (package libcap2-bin);
#   - release builds of bluecaster-core, bluecaster-hci-open, bluecaster-emu,
#     bluecaster-emu-headset, bluecaster-emu-peer, bluecaster-sink,
#     bluecaster-lea-probe and bluecaster-emu-test, and the decoder. Their
#     folders come from the environment: CARGO_TARGET_DIR, BUILD_DIR (the
#     decoder's), OUT.
#
# The machine sees this one's files read-only, has no network, and writes
# to OUT alone. The helper is installed with packaging/linux/install-helper.sh
# there, into a folder in memory.
set -eu
repo=$(cd "$(dirname "$0")/../.." && pwd)
kernel=${KERNEL:-/mnt/c/Program Files/WSL/tools/kernel}
target=${CARGO_TARGET_DIR:-$repo/target}
build=${BUILD_DIR:-$repo/build}
out=${OUT:-$repo/tools/emu/out/hci-socket}
[ "$(id -u)" = 0 ] || { echo "hci_socket_test.sh needs root" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"
# QEMU takes no path with a space here
cp "$kernel" "$work/kernel"
cat > "$work/init" <<INIT
#!/bin/bash
export PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root
export TMPDIR=/run/t
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev 2>/dev/null
mount -t tmpfs run /run
mkdir /run/t /run/out
mount -t 9p -o trans=virtio,version=9p2000.L out9p /run/out
ip link set lo up
run() {
    '$target/release/bluecaster-emu-test' --system --decoder '$build/a2dp_decode/bluecaster_decode' \\
        --out /run/out "\$@" 2>&1 || echo failed >> /run/out/failed
}
run ${*:-'usb/*' 'hci-socket/*'}
if [ -z '$*' ]; then
    mount -t tmpfs local /usr/local
    sh '$repo/packaging/linux/install-helper.sh' '$target/release/bluecaster-hci-open' 2>&1 \\
        || echo failed >> /run/out/failed
    run hci-installed
fi
dmesg | grep -iE 'bluetooth|btusb|BUG|Oops' | tail -20 > /run/out/dmesg.txt
echo done > /run/out/done
sync
echo o > /proc/sysrq-trigger
while :; do :; done  # until it is off
INIT
chmod +x "$work/init"
rm -f "$out/failed" "$out/done"
timeout "${LIMIT:-900}" qemu-system-x86_64 -enable-kvm -cpu host -m 2048 -smp 4 -nographic -no-reboot -net none \
    -kernel "$work/kernel" \
    -virtfs local,path=/,mount_tag=root9p,security_model=none,readonly=on,multidevs=remap \
    -virtfs local,path="$out",mount_tag=out9p,security_model=none,multidevs=remap \
    -append "console=ttyS0 quiet panic=-1 root=root9p rootfstype=9p rootflags=trans=virtio,version=9p2000.L,msize=262144 ro init=$work/init" \
    < /dev/null
if [ -e "$out/failed" ] || [ ! -e "$out/done" ]; then
    echo "FAILED. Details: $out" >&2
    exit 1
fi
echo "Details: $out"
