#!/usr/bin/env bash
# Make an application out of a finished build, and a disk image to install it from:
# scripts/package_macos.sh <program> <version> <output folder>
# LICENSES names a finished list of licences if there is no cargo here.
set -euo pipefail
cd "$(dirname "$0")/.."
program=$1; version=$2; out=$3; mkdir -p "$out"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
app="$work/Paper Agent.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$work/icon.iconset"
install -m755 "$program" "$app/MacOS/paper-agent"
if [ -n "${LICENSES:-}" ]; then cp "$LICENSES" "$app/Resources/THIRD-PARTY-LICENSES.txt"
else python3 scripts/licenses.py "$app/Resources/THIRD-PARTY-LICENSES.txt"; fi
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
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Paper Agent 需要和局域网里的屏幕通信。</string>
</dict></plist>
PLIST
# Without any signature the program is refused on Apple processors.
codesign --force --deep --sign - "$work/Paper Agent.app"
# Dragging the application onto the folder beside it installs it.
mkdir "$work/image"
ditto "$work/Paper Agent.app" "$work/image/Paper Agent.app"
ln -s /Applications "$work/image/Applications"
hdiutil create -quiet -volname "Paper Agent $version" -srcfolder "$work/image" -fs HFS+ -format UDZO -imagekey zlib-level=9 \
  -ov "$out/paper-agent-$version-macos-arm64.dmg"
ls -l "$out"
