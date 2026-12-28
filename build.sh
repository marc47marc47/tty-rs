#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/setenv.app"
cd "$TTY_RS_HOME"
while IFS= read -r -d '' source_file; do
  source_lines=$(awk 'END {print NR}' "$source_file")
  if (( source_lines > 1000 )); then
    echo "$source_file exceeds 1000 lines ($source_lines)" >&2
    exit 1
  fi
done < <(/usr/bin/find src test assets -type f \( -name '*.rs' -o -name '*.py' -o -name '*.ps1' -o -name '*.sh' -o -name '*.html' \) -print0; printf '%s\0' build.rs build_icon.rs build.sh pack-release.sh setenv.app build.ps1 verify.ps1 check-source-lines.ps1)
cargo fmt --check
build_target="${TTY_RS_TARGET_DIR:-$TTY_RS_HOME/target/build}"
cargo build --locked --release --features webview --target-dir "$build_target"
suffix=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) suffix=.exe;; esac
cp "$build_target/release/serial-assistant-rust$suffix" "bin/serial-assistant-rust$suffix"
# Built-in rz/sz for hosts without lrzsz; it has no GUI dependencies.
cp "$build_target/release/rzsz$suffix" "bin/rzsz$suffix"
chmod +x "bin/rzsz$suffix"
if [[ "$(uname -s)" == Darwin ]]; then
  mkdir -p tty-rs.app/Contents/{MacOS,Resources}
  cp "$build_target/release/tty-rs" tty-rs.app/Contents/MacOS/tty-rs
  cp assets/Info.plist tty-rs.app/Contents/Info.plist
  iconset="$TTY_RS_HOME/tmp/tty-rs.iconset"
  mkdir -p "$iconset"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$iconset" -o tty-rs.app/Contents/Resources/tty-rs.icns
else
  cp "$build_target/release/tty-rs$suffix" "tty-rs$suffix"
  chmod +x "tty-rs$suffix" "bin/serial-assistant-rust$suffix"
fi
echo 'Built bin/ desktop app and root WebView launcher.'
