#!/bin/bash
# Builds Aftersweep.app into ./dist. Usage: ./build.sh [--install]   (--install copies it to /Applications)
set -euo pipefail
cd "$(dirname "$0")"
swift build -c release
APP=dist/Aftersweep.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$(swift build -c release --show-bin-path)/Aftersweep" "$APP/Contents/MacOS/Aftersweep"

ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
swift tools/make-icon.swift "$ICONSET/icon_1024.png"
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICONSET/icon_1024.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) "$ICONSET/icon_1024.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
rm "$ICONSET/icon_1024.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Aftersweep</string>
  <key>CFBundleDisplayName</key><string>Aftersweep</string>
  <key>CFBundleIdentifier</key><string>io.github.lpbaril.aftersweep</string>
  <key>CFBundleExecutable</key><string>Aftersweep</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Aftersweep asks macOS for your administrator password to remove files owned by the system.</string>
</dict></plist>
PLIST

codesign --force --deep --sign - "$APP"
echo "Built $APP"
if [[ "${1:-}" == "--install" ]]; then
  rm -rf /Applications/Aftersweep.app
  cp -R "$APP" /Applications/
  echo "Installed to /Applications/Aftersweep.app"
fi
