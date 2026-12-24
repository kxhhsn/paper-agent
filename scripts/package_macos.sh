#!/usr/bin/env bash
# Make an application out of a finished build:
# scripts/package_macos.sh <program> <version> <output folder>
set -euo pipefail
cd "$(dirname "$0")/.."
program=$1; version=$2; out=$3; mkdir -p "$out"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
app="$work/Paper Agent.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$work/icon.iconset"
install -m755 "$program" "$app/MacOS/paper-agent"
python3 scripts/licenses.py "$app/Resources/THIRD-PARTY-LICENSES.txt"
cp LICENSE "$app/Resources/"
for size in 16 32 128 256; do
  sips -z $size $size assets/icon/paper-agent-256.png --out "$work/icon.iconset/icon_${size}x$size.png" >/dev/null
  double=$((size * 2)); [ $double -gt 256 ] && double=256
  sips -z $double $double assets/icon/paper-agent-256.png --out "$work/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$work/icon.iconset" -o "$app/Resources/paper-agent.icns"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Paper Agent</string>
  <key>CFBundleDisplayName</key><string>Paper Agent</string>
  <key>CFBundleIdentifier</key><string>io.github.paper-agent</string>
  <key>CFBundleExecutable</key><string>paper-agent</string>
  <key>CFBundleIconFile</key><string>paper-agent</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Paper Agent 需要和局域网里的屏幕通信。</string>
</dict></plist>
PLIST
# Without any signature the program is refused on Apple processors.
codesign --force --deep --sign - "$work/Paper Agent.app"
ditto -c -k --keepParent "$work/Paper Agent.app" "$out/paper-agent-$version-macos.zip"
ls -l "$out"
