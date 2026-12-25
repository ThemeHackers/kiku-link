#!/bin/sh
# Installs BlueCaster's helper, for those who built BlueCaster or unpacked an
# archive. Run it again after every update of BlueCaster.
#
#   sudo sh packaging/linux/install-helper.sh [--share] [bluecaster-hci-open]
#
# --share also lets BlueCaster share the adapter with the system. Read about
# it in allow-helper.sh first.
#
# To remove it: sudo rm -r /usr/local/libexec/bluecaster
set -e
here=$(cd "$(dirname "$0")" && pwd)
to=/usr/local/libexec/bluecaster
if [ "$(id -u)" != 0 ]; then
    echo "Run this script with sudo." >&2
    exit 1
fi
share=
if [ "${1:-}" = --share ]; then
    share=--share
    shift
fi
from=${1:-}
if [ -z "$from" ]; then
    for dir in "$here" "$here/../../target/release"; do
        [ -f "$dir/bluecaster-hci-open" ] && from=$dir/bluecaster-hci-open && break
    done
fi
if [ ! -f "$from" ]; then
    echo "bluecaster-hci-open was not found. Give its path to this script." >&2
    exit 1
fi
install -d -o root -g root -m 755 "$to"
install -o root -g root -m 755 "$from" "$to/bluecaster-hci-open"
if ! sh "$here/allow-helper.sh" $share "$to/bluecaster-hci-open"; then
    rm -f "$to/bluecaster-hci-open"
    exit 1
fi
echo "Installed $to/bluecaster-hci-open"
