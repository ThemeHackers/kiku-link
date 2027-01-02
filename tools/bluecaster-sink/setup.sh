#!/bin/sh
# Prepares and builds the measuring receiver (Ubuntu / Debian). Safe to run
# again, for example after an update:
#
#     sh setup.sh
#
# Then start the receiver with  sudo ./bluecaster-sink
set -e
cd "$(dirname "$0")"
PATH="$PATH:$HOME/.cargo/bin"

# The decoders are optional: without them, only frame headers are checked
packages="libsbc1 libfreeaptx0 libfdk-aac2 libopus0"
command -v cc >/dev/null 2>&1 || packages="gcc libc6-dev $packages"
command -v cargo >/dev/null 2>&1 || packages="rustup $packages"

if command -v apt-get >/dev/null 2>&1; then
    missing=""
    for p in $packages; do
        dpkg -s "$p" >/dev/null 2>&1 || missing="$missing $p"
    done
    if [ -n "$missing" ]; then
        echo "Installing:$missing"
        sudo apt-get update -qq || true
        for p in $missing; do
            # libfdk-aac2 is in Ubuntu's multiverse and Debian's non-free
            sudo apt-get install -y -qq "$p" || echo "  $p is not available. Continuing without it."
        done
    fi
else
    echo "This script installs packages on Ubuntu and Debian only."
    echo "To decode the audio, install libsbc, libfreeaptx, libfdk-aac and libopus yourself."
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "Rust is missing. Install it from https://rustup.rs, then run this script again." >&2
    exit 1
fi

# The version of Rust comes from rust-toolchain.toml
echo "Building the receiver..."
cargo build --release --locked -p bluecaster-sink --target-dir ../../target
# A receiver that runs keeps its own copy
rm -f bluecaster-sink
cp ../../target/release/bluecaster-sink .

if command -v ufw >/dev/null 2>&1 && sudo -n ufw status 2>/dev/null | grep -q "Status: active"; then
    echo "The firewall is on. Allow the receiver's port with:  sudo ufw allow 51201"
fi
echo "Ready. Start the receiver with:  sudo ./bluecaster-sink   (options: ./bluecaster-sink --help)"
