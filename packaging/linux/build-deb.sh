#!/bin/sh
# Puts the Debian packages together from a release build. Runs on Debian or
# Ubuntu, without root:
#
#   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
#   cargo build --release --locked -p bluecaster-ui
#   sh packaging/linux/build-deb.sh [options]
#
#   --bin-dir <dir>       folder with bluecaster, bluecaster-core and
#                         bluecaster-hci-open (default target/release)
#   --out <dir>           where the .deb files go (default target/dist)
#   --maintainer <text>   "Name <address>" for the packages. Without it they
#                         say that no address is set.
#
# Two packages, so that a computer without a desktop needs none of the
# window's libraries:
#
#   bluecaster-core   the core, its helper, the udev rule and the systemd unit
#   bluecaster        the window, with its entry in the app menu. It needs
#                     bluecaster-core of the same version.
#
# Up to 3.2.0~beta.1.alpha.2-1, "bluecaster" was the core without a window.
# The Breaks and Replaces of bluecaster-core are for the upgrade from it.
#
# The packages need at least the library versions of the system they were
# built on, so build on the oldest system they are for.
#
# Needs dpkg-dev, binutils, libspa-0.2-dev and cargo-about.
set -eu
umask 022

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
bin=$repo/target/release
out=$repo/target/dist
# Of the packages, for changes to them alone
revision=2
maintainer='Seiya Funaoka <MAINTAINER-ADDRESS-NOT-SET@invalid>'
id=io.github.seiyafunaokajp.bluecaster

die() {
    echo "build-deb.sh: $*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || die "unknown option or missing value: $1"
    case $1 in
        --bin-dir) bin=$2 ;;
        --out) out=$2 ;;
        --maintainer) maintainer=$2 ;;
        *) die "unknown option: $1" ;;
    esac
    shift 2
done
for tool in dpkg-deb dpkg-shlibdeps readelf strip cargo cargo-about; do
    command -v $tool >/dev/null || die "$tool is missing"
done
for name in bluecaster bluecaster-core bluecaster-hci-open; do
    [ -f "$bin/$name" ] || die "no $bin/$name: build it first"
done

# --- Version and architecture ---
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml")
[ -n "$version" ] || die "no version in Cargo.toml"
# "~" sorts before everything: 3.2.0~beta.1 is older than 3.2.0
deb_version=$(printf '%s\n' "$version" | sed 's/-/~/')-$revision
machine() {
    readelf -h "$bin/$1" | sed -n 's/^ *Machine: *//p'
}
machine=$(machine bluecaster-core)
if [ "$machine" != "$(machine bluecaster-hci-open)" ] || [ "$machine" != "$(machine bluecaster)" ]; then
    die "the programs differ in architecture"
fi
case $machine in
    *X86-64) arch=amd64 target=x86_64-unknown-linux-gnu ;;
    AArch64) arch=arm64 target=aarch64-unknown-linux-gnu ;;
    *) die "unknown architecture: $machine" ;;
esac

# In a folder of its own: file modes need a Linux file system, which the
# source folder may not be on (WSL)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' HUP INT TERM
mkdir -p "$out"

# --- For each package ---
# start <package>: the package that everything below is for
start() {
    package=$1
    root=$stage/$package
    doc=usr/share/doc/$package
    mkdir -p "$root/DEBIAN"
}
# put <file> <path in the package> [mode]
put() {
    install -D -m "${3:-644}" "$1" "$root/$2"
}
# program <file> <path in the package>: without debug entries
program() {
    put "$1" "$2" 755
    strip --strip-debug "$root/$2"
}
# license <file> <name in the package>
license() {
    put "$1" "$doc/licenses/third-party/$2"
}

commit=$(git -C "$repo" rev-parse HEAD)
note=
if [ -n "$(git -C "$repo" status --porcelain --untracked-files=no)" ]; then
    note="
NOTE: this package was built from a working tree with uncommitted local
modifications on top of the commit above.
"
fi
submodules=$(git -C "$repo" submodule status)
# The template's title names the Windows programs
sed -e '1s/ (.*//' -e '2s/.*/=========================/' "$repo/installer/about.hbs" > "$stage/about.hbs"

# licenses <crate's folder>: BlueCaster's own licences, the overview, the
# licences of the Rust crates and where the source code is
licenses() {
    for f in LICENSE LICENSE-APACHE LICENSE-MIT; do
        put "$repo/$f" "$doc/licenses/bluecaster/$f"
    done
    license "$repo/THIRD_PARTY_LICENSES.md" THIRD_PARTY_LICENSES.md
    cargo about generate --locked --fail --manifest-path "$repo/$1/Cargo.toml" \
        -c "$repo/about.toml" --target $target -o "$root/$doc/licenses/third-party/rust-crates.txt" \
        "$stage/about.hbs"
    cat > "$root/$doc/licenses/README.txt" <<END
BlueCaster $version (Linux, $arch, package $package)

Licences
--------
BlueCaster is licensed under the Apache License 2.0 or the MIT License, at
your option. This folder holds:

    bluecaster/     BlueCaster's own licence: LICENSE, LICENSE-APACHE,
                    LICENSE-MIT
    third-party/    the components this package contains: the overview of
                    all of BlueCaster's, THIRD_PARTY_LICENSES.md, the licence
                    text of each one, and rust-crates.txt, the licences of
                    the Rust crates

Source code
-----------
Repository: https://github.com/SeiyaFunaokaJP/BlueCaster
Commit:     $commit
$note
Pinned submodules (git submodule status: commit, path, description):
$submodules

The complete corresponding source code of BlueCaster's programs and of every
library statically linked into them - including the LGPL-2.1-or-later
libopenaptx and the Fraunhofer FDK AAC codec - is available free of charge
at the repository URL and commit above.
It contains everything needed to rebuild and relink the programs (e.g. with
a modified version of libopenaptx):

    git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
    git checkout $commit
    git submodule update --init --recursive
    cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
    cargo build --release --locked -p bluecaster-ui
    sh packaging/linux/build-deb.sh

See bluecaster/LICENSE and third-party/THIRD_PARTY_LICENSES.md for the
terms of each component; third-party/rust-crates.txt lists the Rust crates.
END
}

# linked <program in the package>...: the packages with the libraries they link
linked() {
    # dpkg-shlibdeps wants a source package
    mkdir -p "$stage/debian"
    printf 'Source: bluecaster\n\nPackage: %s\nArchitecture: any\n' "$package" > "$stage/debian/control"
    # shellcheck disable=SC2046 # one word each
    found=$(cd "$stage" && dpkg-shlibdeps -O $(printf "$package/%s " "$@") | sed -n 's/^shlibs:Depends=//p')
    [ -n "$found" ] || die "dpkg-shlibdeps found no dependencies of $package"
    printf '%s\n' "$found"
}

SOURCE_DATE_EPOCH=$(git -C "$repo" log -1 --format=%ct)
export SOURCE_DATE_EPOCH
# finish <dependencies>: what a Debian package has to have, and the .deb
finish() {
    {
        sed '/^@MIT@$/,$d' "$here/deb/$package/copyright"
        # The licence's text, indented as the format wants it
        sed -e '1,/^Copyright/d' "$repo/LICENSE-MIT" | sed -e '1{/^$/d}' -e 's/^$/./' -e 's/^/ /'
    } > "$root/$doc/copyright"
    gzip -9n > "$root/$doc/changelog.Debian.gz" <<END
bluecaster ($deb_version) unstable; urgency=medium

  * BlueCaster $version. The changes are on
    https://github.com/SeiyaFunaokaJP/BlueCaster/releases

 -- $maintainer  $(LC_ALL=C date -u -R -d "@$SOURCE_DATE_EPOCH")
END
    put "$here/deb/$package/lintian-overrides" "usr/share/lintian/overrides/$package"
    size=$(du -sk --apparent-size "$root/usr" | cut -f1)
    awk -v version="$deb_version" -v arch="$arch" -v maintainer="$maintainer" -v size="$size" -v depends="$1" '
        function fill(key, value,    at) {
            at = index($0, key)
            if (at) $0 = substr($0, 1, at - 1) value substr($0, at + length(key))
        }
        {
            fill("@VERSION@", version); fill("@ARCH@", arch); fill("@MAINTAINER@", maintainer)
            fill("@SIZE@", size); fill("@DEPENDS@", depends)
            print
        }' "$here/deb/$package/control.in" > "$root/DEBIAN/control"
    (cd "$root" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"
    chmod 644 "$root/DEBIAN/control" "$root/DEBIAN/md5sums"
    dpkg-deb --root-owner-group -Zxz --build "$root" "$out/${package}_${deb_version}_$arch.deb"
}

# --- bluecaster-core: the programs ---
start bluecaster-core
program "$bin/bluecaster-core" usr/bin/bluecaster-core
program "$bin/bluecaster-hci-open" usr/libexec/bluecaster/bluecaster-hci-open
# postinst runs it, and it is there for who wants its --share
put "$here/allow-helper.sh" usr/libexec/bluecaster/allow-helper.sh 755

# What the system reads
put "$here/60-bluecaster.rules" usr/lib/udev/rules.d/60-bluecaster.rules
put "$here/bluecaster.service" usr/lib/systemd/user/bluecaster.service
# Examples only: both are for the user to decide
put "$here/modules-load-bluecaster.conf" "$doc/examples/modules-load-bluecaster.conf"
put "$here/autostart-bluecaster-core.desktop" "$doc/examples/BlueCaster.desktop"

# Licences: as in the Windows packages, without what only Windows or the
# window has
ext=$repo/extern
grep -q 'Version 2\.1' "$ext/libopenaptx/COPYING" ||
    die "extern/libopenaptx must be 0.2.0 (THIRD_PARTY_LICENSES.md)"
# The Bluetooth stack here is not BTstack, but the voice codecs use three of
# its files (crates/codecs/sbc-voice-sys)
license "$ext/btstack/LICENSE" BTstack-LICENSE.txt
license "$ext/libldac/LICENSE" libldac-LICENSE.txt
license "$ext/libldac/NOTICE" libldac-NOTICE.txt
license "$ext/libldacdec/LICENSE" libldacdec-LICENSE.txt
# The Bluedroid SBC encoder and the LHDC V5 decoder have no licence file of
# their own; libldac's is the full text
license "$ext/libldac/LICENSE" Apache-2.0.txt
license "$ext/fdk-aac/NOTICE" fdk-aac-NOTICE.txt
license "$ext/libopenaptx/COPYING" libopenaptx-LGPL-2.1.txt
license "$ext/lhdcv5-enc/LICENSE" lhdcv5-enc-LICENSE.txt
license "$ext/opus/COPYING" opus-COPYING.txt
license "$ext/ssc-enc/LICENSE" ssc-enc-LICENSE.txt
license "$repo/crates/codecs/aptx-adaptive/LICENSE" aptx-adaptive-LICENSE.txt
license "$ext/btstack/3rd-party/lc3-google/LICENSE" liblc3-LICENSE.txt
# PipeWire itself is the system's. The programs contain the small inline
# functions of its headers.
spa=/usr/share/doc/libspa-0.2-dev/copyright
[ -f "$spa" ] || die "$spa is missing (package libspa-0.2-dev)"
license "$spa" pipewire-copyright.txt

# The crates of the core, which has all the helper uses but BlueCaster's own
crates() {
    cargo tree --locked --manifest-path "$repo/Cargo.toml" -p "$1" -e normal --prefix none \
        --target $target --format '{p}' | grep -v "($repo" | sed 's/ (.*//' | sort -u
}
crates bluecaster-core-exe > "$stage/core"
crates bluecaster-hci-open > "$stage/helper"
if [ ! -s "$stage/core" ] || [ ! -s "$stage/helper" ]; then
    die "cargo tree lists no crates"
fi
missing=$(comm -13 "$stage/core" "$stage/helper")
[ -z "$missing" ] || die "the licence list is without crates of the helper: $missing"
licenses app/src/core

put "$here/deb/bluecaster-core/postinst" DEBIAN/postinst 755
depends=$(linked usr/bin/bluecaster-core usr/libexec/bluecaster/bluecaster-hci-open)
# A computer without a desktop must not need the window's libraries
case $depends in
    *libwayland* | *libx11* | *libxcb* | *libxkbcommon* | *libfontconfig*)
        die "bluecaster-core links libraries of a desktop: $depends"
        ;;
esac
finish "$depends"

# --- bluecaster: the window ---
start bluecaster
program "$bin/bluecaster" usr/bin/bluecaster
put "$here/$id.desktop" usr/share/applications/$id.desktop
put "$here/$id.metainfo.xml" usr/share/metainfo/$id.metainfo.xml
for icon in "$here"/icons/hicolor/*/apps/"$id".png; do
    put "$icon" "usr/share/icons/${icon#"$here/icons/"}"
done

# Licences: of the icons drawn in the window. The GPUI component library
# embeds Lucide icons. Their licence is in its crate, in the version
# Cargo.lock pins.
lucide=$(cargo metadata --format-version 1 --locked --manifest-path "$repo/Cargo.toml" |
    grep -o '"manifest_path":"[^"]*/gpui-kit-assets-[^"/]*/Cargo\.toml"' | sort -u |
    sed -e 's/^"manifest_path":"//' -e 's/Cargo\.toml"$/LICENSE-LUCIDE/')
[ -f "$lucide" ] || die "the Lucide icons' licence was not found in gpui-kit-assets"
license "$lucide" lucide-LICENSE.txt
license "$repo/app/src/ui/LICENSES/fluentui-system-icons.txt" fluentui-system-icons.txt
licenses app/src/ui

depends=$(linked usr/bin/bluecaster)
finish "$depends"

case $maintainer in
    *NOT-SET*) echo "build-deb.sh: the packages have no maintainer address (--maintainer)" >&2 ;;
esac
