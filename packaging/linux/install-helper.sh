#!/bin/sh
# Installs KikuLink's helper, for those who built KikuLink or unpacked an
# archive. Run it again after every update of KikuLink.
#
#   sudo sh packaging/linux/install-helper.sh [--share] [kikulink-hci-open]
#
# --share also lets KikuLink share the adapter with the system. Read about
# it in allow-helper.sh first.
#
# To remove it: sudo rm -r /usr/local/libexec/kikulink
set -e
here=$(cd "$(dirname "$0")" && pwd)
to=/usr/local/libexec/kikulink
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
        [ -f "$dir/kikulink-hci-open" ] && from=$dir/kikulink-hci-open && break
    done
fi
if [ ! -f "$from" ]; then
    echo "kikulink-hci-open was not found. Give its path to this script." >&2
    exit 1
fi
install -d -o root -g root -m 755 "$to"
install -o root -g root -m 755 "$from" "$to/kikulink-hci-open"
if ! sh "$here/allow-helper.sh" $share "$to/kikulink-hci-open"; then
    rm -f "$to/kikulink-hci-open"
    exit 1
fi
echo "Installed $to/kikulink-hci-open"
