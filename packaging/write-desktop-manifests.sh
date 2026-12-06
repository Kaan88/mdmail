#!/usr/bin/env bash
# mdshared-app reads a dedicated manifest on macOS and the base name on Linux.
set -euo pipefail
dist="${1:?release asset directory}"
version="${2:?release version}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]
base="https://github.com/Kaan88/mdmail/releases/download/v$version"

write_manifest() {
    local manifest="$1" platform="$2" asset="$3" digest bytes
    digest="$(sha256sum "$dist/$asset")"
    bytes="$(wc -c < "$dist/$asset")"
    # The toolkit bounds a downloaded package to 128 MiB.
    (( bytes > 0 && bytes <= 128 * 1024 * 1024 ))
    printf 'manifest: 1\nversion: %s\n%s.asset: %s\n%s.url: %s/%s\n%s.sha256: %s\n%s.size: %d\n' \
        "$version" "$platform" "$asset" "$platform" "$base" "$asset" \
        "$platform" "${digest%% *}" "$platform" "$bytes" > "$dist/$manifest"
}

write_manifest mdmail-update.txt linux-x86_64 "mdmail-$version-linux-x86_64.AppImage"
write_manifest mdmail-update-macos.txt macos-aarch64 "mdmail-$version-macos-aarch64.zip"
