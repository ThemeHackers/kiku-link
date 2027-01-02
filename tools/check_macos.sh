#!/bin/sh
# Lints the macOS code on a computer that is not a Mac. ci.yml runs it on
# Linux for every pull request, so a change that breaks the macOS build shows
# there. Nothing is linked and no test runs: the workflow `macos` does that on
# a real Mac.
#
#     sh tools/check_macos.sh
#
# Arguments go to `cargo clippy` in place of the list of packages:
#
#     sh tools/check_macos.sh -p mac-sys -p os-host
#
# Three things a Mac has are replaced:
#  - BlueCaster's own C libraries are left out (BLUECASTER_CHECK_ONLY), so the
#    submodules are not needed.
#  - The C compiler for `ring` is a stand-in that writes empty files.
#  - The Metal shaders of GPUI are empty files. GPUI's build script makes them
#    on a Mac only, and the code includes them by name.
set -eu

target=aarch64-apple-darwin
cd "$(dirname "$0")/.."

rustup target add "$target"

# Always the same folder: a new path would build `ring` again on every run
tools=${CARGO_TARGET_DIR:-target}/check-macos
mkdir -p "$tools"
tools=$(cd "$tools" && pwd)

# Writes an empty file wherever the caller asks for one (`-o FILE`)
cat > "$tools/cc" <<'STUB'
#!/bin/sh
while [ $# -gt 0 ]; do
    if [ "$1" = -o ] && [ $# -gt 1 ]; then
        : > "$2"
        shift
    fi
    shift
done
STUB

# `ar MODE FILE ...`
cat > "$tools/ar" <<'STUB'
#!/bin/sh
[ $# -lt 2 ] || : > "$2"
STUB

# Runs rustc, for GPUI's drawing crate with the shaders beside the output of
# its build script. The old date keeps Cargo from taking the file for a change.
# bash: Debian's sh drops variables with a `-` in the name, such as
# CARGO_BIN_EXE_bluecaster-emu
cat > "$tools/rustc" <<'STUB'
#!/usr/bin/env bash
case "${CARGO_PKG_NAME:-} ${OUT_DIR:-}" in
gpui-*-apple\ /*)
    # The second one with the crate's feature `runtime_shaders`
    touch -t 200001010000 "$OUT_DIR/shaders.metallib" "$OUT_DIR/stitched_shaders.metal"
    ;;
esac
exec "$@"
STUB
chmod +x "$tools/cc" "$tools/ar" "$tools/rustc"

# Windows only, or BTstack (macOS uses BlueCaster's own Bluetooth stack). A
# new crate is checked unless it is added here
if [ $# -eq 0 ]; then
    set -- --workspace \
        --exclude win-sys --exclude btstack-sys --exclude bt-host \
        --exclude bluecaster-driver --exclude sign-update
fi

BLUECASTER_CHECK_ONLY=1 \
CC_aarch64_apple_darwin="$tools/cc" \
AR_aarch64_apple_darwin="$tools/ar" \
SDKROOT=/ \
RUSTC_WRAPPER="$tools/rustc" \
    cargo clippy "$@" --all-targets --locked --target "$target" -- -D warnings
