#!/bin/sh
# Puts BlueCaster.app together from release builds and packs it into a .dmg.
# Runs on a Mac. installer/README.md, "macOS", says how to build the programs
# first.
#
#   sh packaging/macos/build-bundle.sh [options]
#
#   --bin-dir <dir>    folder with bluecaster and bluecaster-core (default
#                      target/release); given twice, once per architecture,
#                      it makes a universal app
#   --out <dir>        where the .dmg goes (default target/dist)
#   --identity <name>  signing identity (default "-", an ad-hoc signature)
#   --notary-profile <name>
#                      sends the .dmg to Apple's notary service with the login
#                      that notarytool saved under this name, and waits for the
#                      result. Needs a Developer ID as --identity. Not run yet.
#
# Needs Xcode's command line tools and cargo-about.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=$repo/target/dist
identity=-
notary_profile=
bin1=
bin2=

die() {
    echo "build-bundle.sh: $*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || die "unknown option or missing value: $1"
    case $1 in
        --bin-dir)
            if [ -z "$bin1" ]; then
                bin1=$2
            elif [ -z "$bin2" ]; then
                bin2=$2
            else
                die "--bin-dir works at most twice"
            fi
            ;;
        --out) out=$2 ;;
        --identity) identity=$2 ;;
        --notary-profile) notary_profile=$2 ;;
        *) die "unknown option: $1" ;;
    esac
    shift 2
done
bin1=${bin1:-$repo/target/release}
# Said before the build, not after it
[ -z "$notary_profile" ] || [ "$identity" != - ] || die "--notary-profile needs --identity: Apple takes no ad-hoc signature"
[ "$(uname -s)" = Darwin ] || die "this script needs macOS"

# --- Versions ---
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml")
[ -n "$version" ] || die "no version in Cargo.toml"
# macOS takes numbers only: 3.2.0-beta.1.alpha.2 is shown as 3.2.0, and its
# build number is 30200.1.2 (release, beta, alpha). A release has 999 in the
# beta's place and an alpha before the first beta has 0, so that the numbers
# rise in the order of the versions.
short_version=${version%%-*}
bundle_version=$(printf '%s\n' "$version" | awk '
    !/^[0-9]+\.[0-9]+\.[0-9]+(-beta\.[0-9]+(\.alpha\.[0-9]+)?|-alpha\.[0-9]+)?$/ { exit 1 }
    {
        n = split($0, part, /[.-]/)
        beta = 999; alpha = 0
        if (part[4] == "alpha") { beta = 0; alpha = part[5] }
        if (part[4] == "beta") { beta = part[5]; if (n > 5) alpha = part[7] }
        if (part[2] > 99 || part[3] > 99 || (part[4] == "beta" && (beta < 1 || beta > 998))) exit 1
        printf "%d.%d.%d\n", part[1] * 10000 + part[2] * 100 + part[3], beta, alpha
    }') || die "no build number for version $version"

# --- The app's folder ---
stage=$repo/target/macos-bundle
rm -rf "$stage"
root=$stage/root
app=$root/BlueCaster.app
resources=$app/Contents/Resources
licenses=$resources/licenses
mkdir -p "$app/Contents/MacOS" "$licenses/bluecaster" "$licenses/third-party" "$out"

sed -e "s/@SHORT_VERSION@/$short_version/" -e "s/@BUNDLE_VERSION@/$bundle_version/" \
    "$here/Info.plist.in" > "$app/Contents/Info.plist"
# What macOS says when it asks for a permission, in the system's language.
# tools/check_lproj.py compares these files with Info.plist.in. Not run on a
# Mac yet.
for lproj in "$here"/*.lproj; do
    plutil -lint -s "$lproj/InfoPlist.strings" || die "$lproj/InfoPlist.strings is not valid"
    cp -R "$lproj" "$resources/"
done
minimum=$(plutil -extract LSMinimumSystemVersion raw -o - "$app/Contents/Info.plist")

# --- The programs ---
for name in bluecaster bluecaster-core; do
    program=$app/Contents/MacOS/$name
    [ -f "$bin1/$name" ] || die "no $bin1/$name: build it first"
    if [ -n "$bin2" ]; then
        [ -f "$bin2/$name" ] || die "no $bin2/$name: build it first"
        lipo -create "$bin1/$name" "$bin2/$name" -output "$program"
    else
        cp "$bin1/$name" "$program"
    fi
    chmod 755 "$program"
    # Without the debug entries, which hold the build machine's paths. The
    # function names stay, for crash reports.
    strip -S "$program"

    # Only libraries that every Mac has
    foreign=$(otool -L "$program" | awk '/^\t/ && $1 !~ /^\/(usr\/lib|System\/Library)\// { print $1 }')
    [ -z "$foreign" ] || die "$name needs libraries that are not part of macOS: $foreign"

    # Built for the version that Info.plist promises, or an earlier one
    built_for=$(vtool -show-build "$program" | awk '
        /LC_VERSION_MIN_MACOSX/ { old = 1 }
        $1 == "minos" || (old && $1 == "version") { print $2; old = 0 }')
    [ -n "$built_for" ] || die "cannot tell which macOS version $name was built for"
    for v in $built_for; do
        printf '%s %s\n' "$v" "$minimum" | awk '{
            split($1, a, "."); split($2, b, ".")
            exit !(a[1] < b[1] || (a[1] == b[1] && a[2] + 0 <= b[2] + 0))
        }' || die "$name was built for macOS $v, but Info.plist says $minimum"
    done
done

archs=$(lipo -archs "$app/Contents/MacOS/bluecaster")
[ "$archs" = "$(lipo -archs "$app/Contents/MacOS/bluecaster-core")" ] || die "the programs differ in architecture"
case $archs in
    arm64) arch=arm64 targets="--target aarch64-apple-darwin" ;;
    x86_64) arch=x64 targets="--target x86_64-apple-darwin" ;;
    *' '*) arch=universal targets="--target aarch64-apple-darwin --target x86_64-apple-darwin" ;;
    *) die "unknown architecture: $archs" ;;
esac

# --- The icon ---
# The artwork is 1186 x 1171; 1 % of squash fills the square, as in
# app/resources/make_icon.py
iconset=$stage/AppIcon.iconset
mkdir "$iconset"
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $size $size "$repo/app/resources/icon-source.png" --out "$iconset/icon_${size}x${size}.png" > /dev/null
    sips -z $double $double "$repo/app/resources/icon-source.png" --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$iconset" -o "$resources/AppIcon.icns"

# --- Licences: as in the Windows packages, without what only Windows has ---
ext=$repo/extern
grep -q 'Version 2\.1' "$ext/libopenaptx/COPYING" ||
    die "extern/libopenaptx must be 0.2.0 (THIRD_PARTY_LICENSES.md)"
# The GPUI component library embeds Lucide icons. Their licence is in its
# crate, in the version Cargo.lock pins.
lucide=$(cargo metadata --format-version 1 --locked --manifest-path "$repo/Cargo.toml" |
    grep -o '"manifest_path":"[^"]*/gpui-kit-assets-[^"/]*/Cargo\.toml"' | sort -u |
    sed -e 's/^"manifest_path":"//' -e 's/Cargo\.toml"$/LICENSE-LUCIDE/')
[ -f "$lucide" ] || die "the Lucide icons' licence was not found in gpui-kit-assets"
cp "$repo/LICENSE" "$repo/LICENSE-APACHE" "$repo/LICENSE-MIT" "$licenses/bluecaster/"
third=$licenses/third-party
cp "$repo/THIRD_PARTY_LICENSES.md" "$third/"
# The Bluetooth stack here is not BTstack, but the voice codecs use three of
# its files (crates/codecs/sbc-voice-sys)
cp "$ext/btstack/LICENSE" "$third/BTstack-LICENSE.txt"
cp "$ext/libldac/LICENSE" "$third/libldac-LICENSE.txt"
cp "$ext/libldac/NOTICE" "$third/libldac-NOTICE.txt"
cp "$ext/libldacdec/LICENSE" "$third/libldacdec-LICENSE.txt"
# The Bluedroid SBC encoder and the LHDC V5 decoder have no licence file of
# their own; libldac's is the full text
cp "$ext/libldac/LICENSE" "$third/Apache-2.0.txt"
cp "$ext/fdk-aac/NOTICE" "$third/fdk-aac-NOTICE.txt"
cp "$ext/libopenaptx/COPYING" "$third/libopenaptx-LGPL-2.1.txt"
cp "$ext/lhdcv5-enc/LICENSE" "$third/lhdcv5-enc-LICENSE.txt"
cp "$ext/opus/COPYING" "$third/opus-COPYING.txt"
cp "$ext/ssc-enc/LICENSE" "$third/ssc-enc-LICENSE.txt"
cp "$repo/crates/codecs/aptx-adaptive/LICENSE" "$third/aptx-adaptive-LICENSE.txt"
cp "$ext/btstack/3rd-party/lc3-google/LICENSE" "$third/liblc3-LICENSE.txt"
cp "$repo/app/src/ui/LICENSES/fluentui-system-icons.txt" "$third/"
cp "$lucide" "$third/lucide-LICENSE.txt"
# The template's title names the Windows programs
sed -e '1s/ (.*//' -e '2s/.*/=========================/' "$repo/installer/about.hbs" > "$stage/about.hbs"
# $targets is a list of options
# shellcheck disable=SC2086
cargo about generate --workspace --locked --fail --manifest-path "$repo/Cargo.toml" \
    -c "$repo/about.toml" $targets -o "$third/rust-crates.txt" "$stage/about.hbs"

commit=$(git -C "$repo" rev-parse HEAD)
note=
if [ -n "$(git -C "$repo" status --porcelain --untracked-files=no)" ]; then
    note="
NOTE: this app was built from a working tree with uncommitted local
modifications on top of the commit above.
"
fi
cat > "$licenses/README.txt" <<EOF
BlueCaster $version (macOS, $arch)

Licences
--------
BlueCaster is licensed under the Apache License 2.0 or the MIT License, at
your option. This folder holds:

    bluecaster/     BlueCaster's own licence: LICENSE, LICENSE-APACHE,
                    LICENSE-MIT
    third-party/    the components BlueCaster contains: their overview,
                    THIRD_PARTY_LICENSES.md, the licence text of each one,
                    and rust-crates.txt, the licences of the Rust crates

Source code
-----------
Repository: https://github.com/SeiyaFunaokaJP/BlueCaster
Commit:     $commit
$note
Pinned submodules (git submodule status: commit, path, description):
$(git -C "$repo" submodule status)

The complete corresponding source code of these programs and of every
library statically linked into them - including the LGPL-2.1-or-later
libopenaptx and the Fraunhofer FDK AAC codec - is available free of charge
at the repository URL and commit above.
It contains everything needed to rebuild and relink the programs (e.g. with
a modified version of libopenaptx):

    git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
    git checkout $commit
    git submodule update --init --recursive
    export MACOSX_DEPLOYMENT_TARGET=$minimum
    cargo build --release --locked -p bluecaster-core-exe -p bluecaster-ui
    sh packaging/macos/build-bundle.sh

See bluecaster/LICENSE and third-party/THIRD_PARTY_LICENSES.md for the
terms of each component; third-party/rust-crates.txt lists the Rust crates.
EOF
# The window opens the licenses folder beside its program (ui-host, shell.rs).
# Files other than programs cannot be signed there, so it is a link.
ln -s ../Resources/licenses "$app/Contents/MacOS/licenses"

# --- Signature: the core first, then the app around it ---
sign() {
    if [ "$identity" = - ]; then
        codesign --force --sign - "$@"
    else
        # What Apple's notary service asks for
        codesign --force --sign "$identity" --options runtime --timestamp \
            --entitlements "$here/entitlements.plist" "$@"
    fi
}
sign --identifier io.github.seiyafunaokajp.bluecaster.core "$app/Contents/MacOS/bluecaster-core"
sign "$app"
codesign --verify --deep --strict "$app"

# --- The disk image ---
ln -s /Applications "$root/Applications"
dmg=$out/BlueCaster-$version-macos-$arch.dmg
try=1
# hdiutil fails now and then with "Resource busy"
until hdiutil create -volname BlueCaster -srcfolder "$root" -fs HFS+ -format UDZO -ov "$dmg"; do
    [ $try -lt 3 ] || die "hdiutil could not write $dmg"
    try=$((try + 1))
    sleep 5
done

# --- Notarization ---
if [ -n "$notary_profile" ]; then
    codesign --force --sign "$identity" --timestamp "$dmg"
    # A refusal need not be an error here. Then there is no ticket, and
    # stapler fails.
    xcrun notarytool submit "$dmg" --keychain-profile "$notary_profile" --wait
    xcrun stapler staple "$dmg" ||
        die "no notarization for $dmg: xcrun notarytool log <submission ID> --keychain-profile $notary_profile"
    xcrun stapler validate "$dmg"
fi
du -sh "$app" "$dmg"
