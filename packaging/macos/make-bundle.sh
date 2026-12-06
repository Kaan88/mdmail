#!/usr/bin/env bash
set -euo pipefail
binary="${1:?path to mdmail executable}"
out="${2:?output directory}"
version="${3:?release version}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

app="$scratch/mdmail.app"
iconset="$scratch/mdmail.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$iconset" "$out"
install -m 755 "$binary" "$app/Contents/MacOS/mdmail"
lipo -verify_arch arm64 "$app/Contents/MacOS/mdmail"
source_icon="$root/packaging/icons/mdmail-512.png"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$source_icon" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" "$source_icon" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/mdmail.icns"
sed "s/@NUMERIC_VERSION@/${version%%-*}/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

name="mdmail-$version-macos-aarch64"
# The updater consumes a ditto ZIP containing a single top-level .app bundle.
ditto -c -k --keepParent "$app" "$out/$name.zip"
mkdir "$scratch/disk"
mv "$app" "$scratch/disk/"
ln -s /Applications "$scratch/disk/Applications"
hdiutil create -quiet -ov -volname mdmail -srcfolder "$scratch/disk" -format UDZO "$out/$name.dmg"
