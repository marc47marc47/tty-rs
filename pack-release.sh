#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/setenv.app"
cd "$TTY_RS_HOME"
if [[ "${1:-}" != --no-build ]]; then ./build.sh; fi
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
platform=$(uname -s | tr '[:upper:]' '[:lower:]')
case "$platform" in mingw*|msys*|cygwin*) platform=windows;; darwin) platform=macos;; esac
name="tty-rs-$version-$platform-$(uname -m)"
stage=$(mktemp -d "$TTY_RS_HOME/tmp/package.XXXXXXXX")
release="$stage/$name"
mkdir -p "$release"/{bin,etc,data,test,tmp,logs,assets}
suffix=""; [[ "$platform" != windows ]] || suffix=.exe
cp "bin/serial-assistant-rust$suffix" "bin/rzsz$suffix" "$release/bin/"
if [[ "$platform" == macos ]]; then cp -R tty-rs.app "$release/"; else cp "tty-rs$suffix" "$release/"; fi
cp etc/app.json etc/settings.example.json "$release/etc/"
cp assets/icon.png "$release/assets/"
cp README.md setenv.app "$release/"
cp test/*.py "$release/test/"
"${TTY_RS_PYTHON:-python3}" test/third-party-notices.py "$release/third-party"
cp docs/putty-rust-integration.md "$release/"
tar -czf "tmp/$name.tar.gz" -C "$stage" "$name"
echo "Packaged tmp/$name.tar.gz"
