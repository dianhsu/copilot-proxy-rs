#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
profile=${PROFILE:-release}; case "$profile" in release) cargo build --locked --release;; debug) cargo build --locked;; *) exit 2;; esac
root=$PWD; tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
arch=$(dpkg --print-architecture); case "$arch" in amd64) platform=x64;; arm64) platform=arm64;; *) exit 2;; esac
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist "$tmp/debian"; cd "$tmp"
install -Dm755 "$root/target/$profile/copilot-proxy-rs" pkg/usr/bin/copilot-proxy-rs
install -Dm644 "$root/packaging/copilot-proxy.desktop" pkg/usr/share/applications/copilot-proxy.desktop
mkdir -p pkg/DEBIAN
cat > debian/control <<CONTROL
Source: copilot-proxy-rs
Section: net
Priority: optional
Maintainer: Dianhsu <dianhsu@users.noreply.github.com>

Package: copilot-proxy-rs
Architecture: any
Description: Local GitHub Copilot desktop proxy
CONTROL
deps=$(dpkg-shlibdeps -O pkg/usr/bin/copilot-proxy-rs | sed -n 's/^shlibs:Depends=//p'); test -n "$deps"
cat > pkg/DEBIAN/control <<CONTROL
Package: copilot-proxy-rs
Version: $version
Architecture: $arch
Section: net
Priority: optional
Maintainer: Dianhsu <dianhsu@users.noreply.github.com>
Depends: $deps, libvulkan1, xdg-utils
Description: Local GitHub Copilot desktop proxy
CONTROL
out="$root/dist/copilot-proxy-linux-$platform.deb"
dpkg-deb --root-owner-group --build pkg "$out"
test "$(dpkg-deb -f "$out" Architecture)" = "$arch"
desktop-file-validate pkg/usr/share/applications/copilot-proxy.desktop
