#!/bin/bash
# Build a single-executable, ad-hoc-signed macOS application.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -s) == Darwin ]] || { echo '需要 macOS' >&2; exit 1; }
profile=${PROFILE:-release}
case "$profile" in release) cargo build --locked --release;; debug) cargo build --locked;; *) exit 2;; esac
app="target/$profile/Copilot Proxy.app"
mkdir -p "$app/Contents/MacOS"
cp "target/$profile/copilot-proxy-rs" "$app/Contents/MacOS/CopilotProxy"
# Remove the previous prototype's bundled runtime on an incremental rebuild.
rm -f "$app/Contents/MacOS/node"
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Copilot Proxy</string>
<key>CFBundleIdentifier</key><string>io.dianhsu.copilot-proxy-gpui</string>
<key>CFBundleExecutable</key><string>CopilotProxy</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
printf '%s\n' "$PWD/$app"
