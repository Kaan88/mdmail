#!/usr/bin/env bash
# Use the same pinned AppImage tools as mdview. The direct AppRun link lets the
# toolkit verify which running AppImage owns mdmail before it replaces the file.
# GTK 3, WebKitGTK 4.1 and its web/network subprocesses come from the host's
# packages. Keep AppRun as a direct link so the updater can identify the image.
set -euo pipefail
binary="${1:?path to mdmail executable}"
out="${2:?output directory}"
version="${3:?release version}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

tool="$scratch/appimagetool.AppImage"
runtime="$scratch/runtime-x86_64"
curl -fsSL https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage -o "$tool"
curl -fsSL https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 -o "$runtime"
printf '%s  %s\n' \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 "$tool" \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d "$runtime" | sha256sum --check
chmod +x "$tool"

appdir="$scratch/AppDir"
mkdir -p "$appdir/usr/bin" "$out"
install -m 755 "$binary" "$appdir/usr/bin/mdmail"
install -m 644 "$root/packaging/linux/mdmail.desktop" "$appdir/mdmail.desktop"
install -m 644 "$root/packaging/icons/mdmail-256.png" "$appdir/mdmail.png"
ln -s mdmail.png "$appdir/.DirIcon"
ln -s usr/bin/mdmail "$appdir/AppRun"

image="$out/mdmail-$version-linux-x86_64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream --runtime-file "$runtime" "$appdir" "$image"
chmod 755 "$image"
