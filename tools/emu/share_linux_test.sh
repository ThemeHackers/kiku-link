#!/bin/bash
# The suite share-linux of bluecaster-emu-test in a virtual machine: for WSL,
# whose kernel has neither /dev/vhci nor /dev/uhid, and for not touching this
# computer's Bluetooth.
#
#   ROOT=<folder> tools/emu/share_linux_test.sh [case ...]
#
# It also runs the suites usb and hci-socket when they are named. They need
# release builds of bluecaster-sink and bluecaster-lea-probe, too.
#
# It needs, on the machine that runs it:
#   - root, /dev/kvm and qemu-system-x86_64 (package qemu-system-x86);
#   - ROOT, the files of a Linux system: this one's (/, the default), or
#     another one's, such as the mounted layers of an installation image
#     (docs/shared-radio-dev.md). It has BlueZ, D-Bus and libcap's setcap, and
#     the kernel modules of KERNEL: hci_vhci, uhid, hidp, hid-generic, 9p,
#     overlay, btusb and vhci-hcd. It is only read;
#   - KERNEL, that system's kernel. The default is the newest of ROOT/boot;
#   - debug builds of bluecaster-core and bluecaster-hci-open, release builds
#     of bluecaster-emu, bluecaster-emu-headset, bluecaster-emu-peer and
#     bluecaster-emu-test, and the decoder. Their folders come from the
#     environment: CARGO_TARGET_DIR, BUILD_DIR (the decoder's), OUT.
#
# The machine has no network, and writes to OUT and its own memory alone.
set -eu
repo=$(cd "$(dirname "$0")/../.." && pwd)
root=$(cd "${ROOT:-/}" && pwd)
kernel=${KERNEL:-$(ls -v "$root"/boot/vmlinuz-* | tail -1)}
target=${CARGO_TARGET_DIR:-$repo/target}
build=${BUILD_DIR:-$repo/build}
out=${OUT:-$repo/tools/emu/out/share-linux}
[ "$(id -u)" = 0 ] || { echo "share_linux_test.sh needs root" >&2; exit 1; }
version=$(file -bL "$kernel" | sed -n 's/.*version \([^ ]*\).*/\1/p')
modules=$root/lib/modules/$version
[ -d "$modules" ] || { echo "no modules of $version in $root" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out" "$work/first/"{bin,modules,proc,dev,lower,memory,host,new}
cp "$kernel" "$work/kernel"

# The first programs and modules, until the folders of this machine are there
for program in bash mount mkdir insmod chroot; do
    path=$(command -v $program)
    cp -L "$path" "$work/first/bin/$program"
    ldd "$path" | grep -o '/[^ ]*' | while read -r library; do
        mkdir -p "$work/first$(dirname "$library")"
        [ -e "$work/first$library" ] || cp -L "$library" "$work/first$library"
    done
done
i=10
modprobe -d "$root" -S "$version" --show-depends -a 9pnet_virtio 9p overlay | sed -n 's/^insmod \([^ ]*\).*/\1/p' \
    | awk '!seen[$0]++' | while read -r module; do
    cp "$module" "$work/first/modules/$((i++))-$(basename "$module")"
done
cat > "$work/first/init" <<'INIT'
#!/bin/bash
export PATH=/bin
mount -t proc proc /proc
mount -t devtmpfs dev /dev
for m in /modules/*; do insmod "$m"; done
options=trans=virtio,version=9p2000.L,msize=262144
mount -t 9p -o $options,ro,cache=loose system9p /lower
mount -t 9p -o $options,ro,cache=loose host9p /host
mount -t tmpfs memory /memory
mkdir /memory/up /memory/work
mount -t overlay -o lowerdir=/lower,upperdir=/memory/up,workdir=/memory/work system /new
mkdir -p /new/run/bluecaster
mount -t 9p -o $options out9p /new/srv
mount --bind /host /new/media
mount --move -n /dev /new/dev
exec chroot /new /bin/bash /srv/.start.sh
INIT
chmod +x "$work/first/init"
(cd "$work/first" && find . | cpio -o -H newc --quiet) > "$work/initrd"

# The system itself
cat > "$out/.start.sh" <<START
export PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root LANG=C.UTF-8
export TMPDIR=/run/t
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t tmpfs run /run
mkdir -p /dev/pts && mount -t devpts pts /dev/pts
mkdir -p /run/t /run/dbus /run/lock
[ -e /var/run ] || ln -s /run /var/run
ip link set lo up
# This machine's folders, where they are there
for folder in '$repo' '$target' '$build'; do
    [ -e "\$folder" ] && [ "\$(stat -c %i "\$folder")" = "\$(stat -c %i "/media\$folder")" ] && continue
    mkdir -p "\$folder" && mount --bind "/media\$folder" "\$folder"
done
[ -s /etc/machine-id ] || echo 0123456789abcdef0123456789abcdef > /etc/machine-id
'$target/release/bluecaster-emu-test' --system --decoder '$build/a2dp_decode/bluecaster_decode' \\
    --bluecaster '$target/debug/bluecaster-core' --hci-open '$target/debug/bluecaster-hci-open' \\
    --out /srv ${*:-'share-linux/*'} 2>&1 \\
    || echo failed >> /srv/failed
dmesg > /srv/dmesg.txt
echo done > /srv/done
sync
echo o > /proc/sysrq-trigger
while :; do sleep 1; done  # until it is off
START
rm -f "$out/failed" "$out/done"
timeout "${LIMIT:-900}" qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -nographic -no-reboot -net none \
    -kernel "$work/kernel" -initrd "$work/initrd" \
    -virtfs local,path="$root",mount_tag=system9p,security_model=none,readonly=on,multidevs=remap \
    -virtfs local,path=/,mount_tag=host9p,security_model=none,readonly=on,multidevs=remap \
    -virtfs local,path="$out",mount_tag=out9p,security_model=none,multidevs=remap \
    -append "console=ttyS0 quiet panic=-1 module.sig_enforce=0" < /dev/null
if [ -e "$out/failed" ] || [ ! -e "$out/done" ]; then
    echo "FAILED. Details: $out" >&2
    exit 1
fi
echo "Details: $out"
