#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/package-macos.sh
app="target/${PROFILE:-release}/Copilot Proxy.app"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/image" dist
ditto "$app" "$tmp/image/Copilot Proxy.app"
ln -s /Applications "$tmp/image/Applications"
dmg=dist/copilot-proxy-macos-arm64.dmg
hdiutil create -ov -format UDZO -fs HFS+ -volname 'Copilot Proxy' -srcfolder "$tmp/image" "$dmg"
hdiutil verify "$dmg"
mkdir "$tmp/mount"
hdiutil attach -readonly -nobrowse -mountpoint "$tmp/mount" "$dmg"
trap 'hdiutil detach "$tmp/mount"; rm -rf "$tmp"' EXIT
codesign --verify --deep --strict "$tmp/mount/Copilot Proxy.app"
test "$(readlink "$tmp/mount/Applications")" = /Applications
lipo "$tmp/mount/Copilot Proxy.app/Contents/MacOS/CopilotProxy" -verify_arch arm64
