#!/usr/bin/env bash
# Use the same pinned AppImage tools as mdview. The direct AppRun link lets the
# toolkit verify which running AppImage owns mdmail before it replaces the file.
# Only the optional engine links GTK 3 and WebKitGTK 4.1 from the host.
set -euo pipefail
out="${1:?output directory}"
version="${2:?release version}"
servo_lib="${3:-}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
engine_features="linux-appimage-engine"
loader_features="linux-appimage-loader"
if [ -n "$servo_lib" ]; then
    if [ ! -f "$servo_lib" ]; then
        echo "missing Servo engine library: $servo_lib" >&2
        exit 1
    fi
    engine_features="$engine_features,servo-reader"
    loader_features="$loader_features,servo-reader"
fi
cargo build --manifest-path "$root/Cargo.toml" --release --locked -j 4 \
    --no-default-features --features "$engine_features" --example mdmail_web_engine
cargo build --manifest-path "$root/Cargo.toml" --release --locked -j 4 \
    --no-default-features --features "$loader_features" --bin mdmail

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
mkdir -p "$appdir/usr/bin" "$appdir/usr/lib" "$out"
install -m 755 "$CARGO_TARGET_DIR/release/mdmail" "$appdir/usr/bin/mdmail"
install -m 644 "$CARGO_TARGET_DIR/release/examples/libmdmail_web_engine.so" "$appdir/usr/lib/mdmail-web-engine.so"
if [ -n "$servo_lib" ]; then
    install -m 644 "$servo_lib" "$appdir/usr/lib/libmdmail_servo.so"
fi
install -m 644 "$root/packaging/linux/mdmail.desktop" "$appdir/mdmail.desktop"
install -m 644 "$root/packaging/icons/mdmail-256.png" "$appdir/mdmail.png"
ln -s mdmail.png "$appdir/.DirIcon"
ln -s usr/bin/mdmail "$appdir/AppRun"

image="$out/mdmail-$version-linux-x86_64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream --runtime-file "$runtime" "$appdir" "$image"
chmod 755 "$image"
