#!/bin/bash
# Builds Aftersweep.app into ./dist.
# Usage: ./build.sh [--install] [--release]
#   --install  copies the app to /Applications
#   --release  builds for Apple Silicon and Intel, and zips the app as dist/Aftersweep-<version>.zip
set -euo pipefail
cd "$(dirname "$0")"
VERSION=1.1.1
BUILD_NUMBER=3
INSTALL=0; RELEASE=0
for arg in "$@"; do
  case "$arg" in
    --install) INSTALL=1 ;;
    --release) RELEASE=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 1 ;;
  esac
done
BUILD=(swift build -c release)
[[ $RELEASE == 1 ]] && BUILD+=(--arch arm64 --arch x86_64)
"${BUILD[@]}"
APP=dist/Aftersweep.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$("${BUILD[@]}" --show-bin-path)/Aftersweep" "$APP/Contents/MacOS/Aftersweep"

# The app icon comes from Resources/AppIcon.png (1024x1024, transparent around the tile).
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s Resources/AppIcon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) Resources/AppIcon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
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
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD_NUMBER</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Aftersweep asks macOS for your administrator password to remove files owned by the system.</string>
</dict></plist>
PLIST

codesign --force --deep --sign - "$APP"
echo "Built $APP"
if [[ $RELEASE == 1 ]]; then
  ZIP="dist/Aftersweep-$VERSION.zip"
  rm -f "$ZIP"
  ditto -c -k --norsrc --noextattr --noqtn --keepParent "$APP" "$ZIP"
  echo "Zipped $ZIP"
fi
if [[ $INSTALL == 1 ]]; then
  rm -rf /Applications/Aftersweep.app
  cp -R "$APP" /Applications/
  echo "Installed to /Applications/Aftersweep.app"
fi
