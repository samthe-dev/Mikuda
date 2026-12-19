#!/bin/sh
# Make mikuda_<version>_amd64.deb from a release build.
# Needs: cargo build --release first, and dpkg-deb.
set -eu
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ROOT=$(mktemp -d)
trap 'rm -rf "$ROOT"' EXIT
chmod 755 "$ROOT"
mkdir -p "$ROOT/DEBIAN" "$ROOT/usr/bin" \
    "$ROOT/usr/share/applications" \
    "$ROOT/usr/share/icons/hicolor/64x64/apps" \
    "$ROOT/usr/share/doc/mikuda"
install -m 755 target/release/mikuda "$ROOT/usr/bin/mikuda"
install -m 644 installer/linux/mikuda.desktop \
    "$ROOT/usr/share/applications/mikuda.desktop"
install -m 644 docs/moved/assets/mikuda.png \
    "$ROOT/usr/share/icons/hicolor/64x64/apps/mikuda.png"
install -m 644 LICENSE "$ROOT/usr/share/doc/mikuda/copyright"
cat > "$ROOT/DEBIAN/control" <<CONTROL
Package: mikuda
Version: $VERSION
Section: utils
Priority: optional
Architecture: amd64
Depends: libc6, libgcc-s1, libssl3, libasound2t64 | libasound2
Recommends: at-spi2-core, gnome-keyring, xdg-utils, zip, unzip, fontconfig
Maintainer: Mikuda contributors
Homepage: https://github.com/ferdousmikdad/Mikuda
Description: A voice assistant that uses your computer for you
 Mikuda listens (or reads what you type) and clicks and types in the
 apps you already have, under safety rules: risky actions wait for
 your own click, touching the mouse pauses it, and Esc twice stops it.
 .
 On Linux it needs an X11 session (Linux Mint's default). Wayland is
 not supported yet.
CONTROL
find "$ROOT" -type d -exec chmod 755 {} +
dpkg-deb --build --root-owner-group "$ROOT" "mikuda_${VERSION}_amd64.deb"
echo "mikuda_${VERSION}_amd64.deb"
