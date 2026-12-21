#!/bin/bash
# Builds Aftersweep.app into ./dist.
# Usage: ./build.sh [--install] [--release] [--print-info-plist]
#   --install           copies the app to /Applications
#   --release           builds for Apple Silicon and Intel, and zips the app as dist/Aftersweep-<version>.zip
#   --print-info-plist  prints the Info.plist a build would write and builds nothing
# Update checks: set both AFTERSWEEP_FEED_URL and AFTERSWEEP_SPARKLE_PUBLIC_KEY to give the app an update feed
# (only published releases do). With neither, the app never checks for updates.
set -euo pipefail
cd "$(dirname "$0")"
VERSION=1.1.3
BUILD_NUMBER=5
INSTALL=0; RELEASE=0; PRINT_PLIST=0
for arg in "$@"; do
  case "$arg" in
    --install) INSTALL=1 ;;
    --release) RELEASE=1 ;;
    --print-info-plist) PRINT_PLIST=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 1 ;;
  esac
done
FEED_URL=${AFTERSWEEP_FEED_URL:-}
FEED_KEY=${AFTERSWEEP_SPARKLE_PUBLIC_KEY:-}
if [[ -n $FEED_URL && -z $FEED_KEY ]] || [[ -z $FEED_URL && -n $FEED_KEY ]]; then
  echo "Set both AFTERSWEEP_FEED_URL and AFTERSWEEP_SPARKLE_PUBLIC_KEY, or neither." >&2
  exit 1
fi

# The same rules as the app's UpdateConfiguration: an https feed with a host, or (test builds only) an http feed
# on this Mac; a key that is base64 for 32 bytes. Prints https or loopback, or nothing for any other URL.
feed_kind() {
  local url
  url=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
  if [[ $url =~ ^https://[^/?#@:]+(:[0-9]+)?([/?#].*)?$ ]]; then echo https
  elif [[ $url =~ ^http://(127\.0\.0\.1|localhost)(:[0-9]+)?([/?#].*)?$ ]]; then echo loopback
  fi
}
FEED_KIND=
if [[ -n $FEED_URL ]]; then
  FEED_KIND=$(feed_kind "$FEED_URL")
  if [[ -z $FEED_KIND ]]; then
    echo "AFTERSWEEP_FEED_URL must be an https URL (or, for a test build, http://127.0.0.1 or http://localhost)." >&2
    exit 1
  fi
  if ! [[ $FEED_KEY =~ ^[A-Za-z0-9+/]{43}=$ ]]; then
    echo "AFTERSWEEP_SPARKLE_PUBLIC_KEY must be the public key generate_keys prints (base64 of 32 bytes)." >&2
    exit 1
  fi
fi

xml_escape() { local v=${1//&/&amp;}; v=${v//</&lt;}; printf '%s' "${v//>/&gt;}"; }

info_plist() {
  cat <<PLIST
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
PLIST
  if [[ -n $FEED_URL ]]; then
    printf '  <key>SUFeedURL</key><string>%s</string>\n' "$(xml_escape "$FEED_URL")"
    printf '  <key>SUPublicEDKey</key><string>%s</string>\n' "$(xml_escape "$FEED_KEY")"
  fi
  if [[ $FEED_KIND == loopback ]]; then
    # Test builds only: lets Sparkle read a feed served on this Mac over http.
    echo '  <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>'
  fi
  echo '</dict></plist>'
}

if [[ $PRINT_PLIST == 1 ]]; then
  info_plist
  exit 0
fi
[[ -z $FEED_URL ]] && echo "No update feed: this build won't check for updates." >&2

BUILD=(swift build -c release)
[[ $RELEASE == 1 ]] && BUILD+=(--arch arm64 --arch x86_64)
"${BUILD[@]}"
BIN=$("${BUILD[@]}" --show-bin-path)
APP=dist/Aftersweep.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks"
cp "$BIN/Aftersweep" "$APP/Contents/MacOS/Aftersweep"

# Sparkle (in-app updates). ditto keeps the framework's symlinks. The XPC services are only for sandboxed apps.
SPARKLE="$APP/Contents/Frameworks/Sparkle.framework"
ditto "$BIN/Sparkle.framework" "$SPARKLE"
rm -rf "$SPARKLE/Versions/B/XPCServices" "$SPARKLE/XPCServices"

# The app icon comes from Resources/AppIcon.png (1024x1024, transparent around the tile).
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s Resources/AppIcon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) Resources/AppIcon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

info_plist > "$APP/Contents/Info.plist"

# Signs nested code first, then the app (no --deep). Ad hoc for now.
sign_app() {
  local id=-
  codesign --force --sign "$id" "$SPARKLE/Versions/B/Autoupdate"
  codesign --force --sign "$id" "$SPARKLE/Versions/B/Updater.app"
  codesign --force --sign "$id" "$SPARKLE"
  codesign --force --sign "$id" "$APP"
}
sign_app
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
