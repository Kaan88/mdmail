#!/usr/bin/env bash
set -euo pipefail
binary="${1:?path to mdmail executable}"
out="${2:?output directory}"
version="${3:?release version}"
servo_lib="${4:-}"
sign_identity="${CODESIGN_IDENTITY:--}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
if [ -n "$servo_lib" ] && [ ! -f "$servo_lib" ]; then
    echo "missing Servo engine library: $servo_lib" >&2
    exit 1
fi
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

app="$scratch/mdmail.app"
iconset="$scratch/mdmail.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$iconset" "$out"
install -m 755 "$binary" "$app/Contents/MacOS/mdmail"
lipo "$app/Contents/MacOS/mdmail" -verify_arch arm64
if [ -n "$servo_lib" ]; then
    mkdir -p "$app/Contents/Frameworks"
    install -m 755 "$servo_lib" "$app/Contents/Frameworks/libmdmail_servo.dylib"
    lipo "$app/Contents/Frameworks/libmdmail_servo.dylib" -verify_arch arm64
fi
source_icon="$root/packaging/icons/mdmail-512.png"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$source_icon" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" "$source_icon" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/mdmail.icns"
sed "s/@NUMERIC_VERSION@/${version%%-*}/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
# Sign inside-out so embedded frameworks/dylibs are covered before the bundle seal
# (required by strict verification and Apple notarization).
sign_flags=(--force --sign "$sign_identity")
if [ "$sign_identity" != "-" ]; then
    sign_flags+=(--options runtime --timestamp)
fi
if [ -n "$servo_lib" ]; then
    codesign "${sign_flags[@]}" "$app/Contents/Frameworks/libmdmail_servo.dylib"
fi
codesign "${sign_flags[@]}" "$app"
codesign --verify --deep --strict "$app"

name="mdmail-$version-macos-aarch64"
# The updater consumes a ditto ZIP containing a single top-level .app bundle.
ditto -c -k --keepParent "$app" "$out/$name.zip"
mkdir "$scratch/disk"
mv "$app" "$scratch/disk/"
ln -s /Applications "$scratch/disk/Applications"
# hdiutil fails now and then on a busy machine ("Resource busy"); the same command works a moment later.
for try in 1 2 3 4 5; do
    if hdiutil create -ov -volname mdmail -srcfolder "$scratch/disk" -format UDZO "$out/$name.dmg"; then break; fi
    if [ "$try" = 5 ]; then echo "The disk image could not be made." >&2; exit 1; fi
    sleep $((try * 5))
done
