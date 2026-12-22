#!/bin/bash
# Builds Aftersweep.app into ./dist.
# Usage: ./build.sh [--install] [--release] [--print-info-plist] [--publish] [--check-publishable <app>]
#   --install           copies the app to /Applications
#   --release           builds for Apple Silicon and Intel, and zips the app as dist/Aftersweep-<version>.zip
#                       (ad hoc signed: for testing and CI, not for publishing)
#   --print-info-plist  prints the Info.plist a build would write and builds nothing
#   --publish           the maintainer's release build: Developer ID signing with the hardened runtime,
#                       notarization, stapling, and a Sparkle feed (dist/appcast.xml). Settings come from the
#                       environment or ./publish.env (see publish.env.example).
#   --check-publishable <app>  checks that an app is Developer ID signed, hardened, notarized and accepted by
#                       Gatekeeper; exits 1 naming the first check that fails
# Update checks: set both AFTERSWEEP_FEED_URL and AFTERSWEEP_SPARKLE_PUBLIC_KEY to give the app an update feed
# (only published releases do). With neither, the app never checks for updates.
set -euo pipefail
cd "$(dirname "$0")"
INSTALL=0; RELEASE=0; PRINT_PLIST=0; PUBLISH=0; CHECK_APP=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --install) INSTALL=1 ;;
    --release) RELEASE=1 ;;
    --print-info-plist) PRINT_PLIST=1 ;;
    --publish) PUBLISH=1; RELEASE=1 ;;
    --check-publishable)
      [[ $# -ge 2 ]] || { echo "--check-publishable needs the path of an app" >&2; exit 1; }
      CHECK_APP=$2; shift ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
  esac
  shift
done
# The maintainer's settings. Read only when publishing, so other builds never pick up a feed or a version.
if [[ $PUBLISH == 1 && -f publish.env ]]; then set -a; . ./publish.env; set +a; fi
VERSION=${AFTERSWEEP_VERSION:-1.1.3}
BUILD_NUMBER=${AFTERSWEEP_BUILD_NUMBER:-5}
if ! [[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$ && $BUILD_NUMBER =~ ^[0-9]+$ ]]; then
  echo "Version $VERSION ($BUILD_NUMBER) isn't a version like 1.2.0 with a whole build number." >&2
  exit 1
fi

# The checks a published app must pass. Prints the first one that fails.
# Command output is captured before it is searched: with pipefail, a command piped into grep -q can fail only
# because grep stopped reading at the match.
check_publishable() {
  local app=$1 signature
  [[ -d $app ]] || { echo "Not publishable: $app doesn't exist." >&2; return 1; }
  codesign --verify --deep --strict "$app" 2>/dev/null \
    || { echo "Not publishable: the code signature of $app doesn't verify." >&2; return 1; }
  signature=$(codesign -dvv "$app" 2>&1) \
    || { echo "Not publishable: can't read the code signature of $app." >&2; return 1; }
  grep -q '^Authority=Developer ID Application:' <<<"$signature" \
    || { echo "Not publishable: $app isn't signed with a Developer ID Application certificate." >&2; return 1; }
  grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\(([a-z-]+,)*runtime' <<<"$signature" \
    || { echo "Not publishable: $app doesn't use the hardened runtime." >&2; return 1; }
  xcrun stapler validate -q "$app" >/dev/null 2>&1 \
    || { echo "Not publishable: $app has no stapled notarization ticket." >&2; return 1; }
  spctl --assess --type execute "$app" 2>/dev/null \
    || { echo "Not publishable: Gatekeeper doesn't accept $app." >&2; return 1; }
}
if [[ -n $CHECK_APP ]]; then
  check_publishable "$CHECK_APP"
  echo "$CHECK_APP is publishable."
  exit 0
fi

# A feed from an earlier run must never sit next to this run's zip.
[[ $PRINT_PLIST == 1 ]] || rm -rf dist/appcast.xml dist/feed

PUBLISHED_FEED=https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml
SPARKLE_BIN=.build/artifacts/sparkle/Sparkle/bin
if [[ $PUBLISH == 1 ]]; then
  # A published build reads the real feed. Only a test run, with a test version like 1.2.0-test.1, may point at a
  # feed on this Mac, so a test build can't be mistaken for a release.
  if [[ -n ${AFTERSWEEP_FEED_URL:-} ]]; then
    [[ $(printf '%s' "$AFTERSWEEP_FEED_URL" | tr '[:upper:]' '[:lower:]') == http://127.0.0.1* \
       || $(printf '%s' "$AFTERSWEEP_FEED_URL" | tr '[:upper:]' '[:lower:]') == http://localhost* ]] \
      || { echo "Can't publish: AFTERSWEEP_FEED_URL is only for test runs with a feed on this Mac." >&2; exit 1; }
    [[ $VERSION == *-* ]] \
      || { echo "Can't publish: a test feed needs a test version like 1.2.0-test.1 (AFTERSWEEP_VERSION)." >&2; exit 1; }
    DOWNLOAD_PREFIX=${AFTERSWEEP_DOWNLOAD_URL_PREFIX:-${AFTERSWEEP_FEED_URL%/*}/}
  else
    [[ $VERSION != *-* ]] \
      || { echo "Can't publish: $VERSION is a test version; it needs a test feed (AFTERSWEEP_FEED_URL)." >&2; exit 1; }
    AFTERSWEEP_FEED_URL=$PUBLISHED_FEED
    [[ -z ${AFTERSWEEP_DOWNLOAD_URL_PREFIX:-} ]] \
      || { echo "Can't publish: AFTERSWEEP_DOWNLOAD_URL_PREFIX is only for test runs." >&2; exit 1; }
    DOWNLOAD_PREFIX=https://github.com/lpbaril/aftersweep/releases/download/v$VERSION/
  fi
  missing=()
  [[ -n ${AFTERSWEEP_SIGN_IDENTITY:-} ]] || missing+=(AFTERSWEEP_SIGN_IDENTITY)
  [[ -n ${AFTERSWEEP_NOTARY_PROFILE:-} ]] || missing+=(AFTERSWEEP_NOTARY_PROFILE)
  [[ -n ${AFTERSWEEP_RELEASE_NOTES:-} ]] || missing+=(AFTERSWEEP_RELEASE_NOTES)
  if [[ ${#missing[@]} -gt 0 ]]; then
    echo "Can't publish: set ${missing[*]} (in the environment or publish.env; see publish.env.example)." >&2
    exit 1
  fi
  [[ -f $AFTERSWEEP_RELEASE_NOTES ]] \
    || { echo "Can't publish: the release notes file $AFTERSWEEP_RELEASE_NOTES doesn't exist." >&2; exit 1; }
  [[ $AFTERSWEEP_SIGN_IDENTITY == "Developer ID Application:"* ]] \
    || { echo "Can't publish: AFTERSWEEP_SIGN_IDENTITY must be a \"Developer ID Application: …\" identity." >&2; exit 1; }
  IDENTITIES=$(security find-identity -v -p codesigning)
  grep -Fq "\"$AFTERSWEEP_SIGN_IDENTITY\"" <<<"$IDENTITIES" \
    || { echo "Can't publish: the keychain has no valid identity named $AFTERSWEEP_SIGN_IDENTITY." >&2; exit 1; }
  [[ -z ${AFTERSWEEP_SPARKLE_PUBLIC_KEY:-} ]] \
    || { echo "Can't publish: don't set AFTERSWEEP_SPARKLE_PUBLIC_KEY; the key comes from the keychain." >&2; exit 1; }
  [[ -x $SPARKLE_BIN/generate_keys ]] || swift package resolve >/dev/null
  SPARKLE_ACCOUNT=${AFTERSWEEP_SPARKLE_ACCOUNT:-ed25519}
  AFTERSWEEP_SPARKLE_PUBLIC_KEY=$("$SPARKLE_BIN/generate_keys" --account "$SPARKLE_ACCOUNT" -p 2>/dev/null || true)
  [[ -n $AFTERSWEEP_SPARKLE_PUBLIC_KEY ]] \
    || { echo "Can't publish: no Sparkle key for account $SPARKLE_ACCOUNT in the keychain (see generate_keys)." >&2; exit 1; }
fi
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

# Signs nested code first, then the app (no --deep): ad hoc with "-", or a Developer ID with the hardened
# runtime and a secure timestamp. The app sends no Apple Events itself, so it needs no entitlements.
sign_app() {
  local id=$1 opts=()
  [[ $id == - ]] || opts=(--options runtime --timestamp)
  codesign --force --sign "$id" "${opts[@]+"${opts[@]}"}" "$SPARKLE/Versions/B/Autoupdate"
  codesign --force --sign "$id" "${opts[@]+"${opts[@]}"}" "$SPARKLE/Versions/B/Updater.app"
  codesign --force --sign "$id" "${opts[@]+"${opts[@]}"}" "$SPARKLE"
  codesign --force --sign "$id" "${opts[@]+"${opts[@]}"}" "$APP"
}

# swift build adds a run path into the Xcode toolchain on the build Mac. A published app must not look there.
drop_build_machine_rpaths() {
  local bin=$1 p
  for p in $(otool -l "$bin" | awk '$1 == "cmd" && $2 == "LC_RPATH" { getline; getline; print $2 }' | sort -u); do
    case "$p" in /Applications/*|/Library/Developer/*) install_name_tool -delete_rpath "$p" "$bin" ;; esac
  done
}

zip_app() {
  rm -f "$2"
  ditto -c -k --norsrc --noextattr --noqtn --keepParent "$1" "$2"
}

ZIP="dist/Aftersweep-$VERSION.zip"
if [[ $PUBLISH == 0 ]]; then
  sign_app -
  echo "Built $APP"
  if [[ $RELEASE == 1 ]]; then
    zip_app "$APP" "$ZIP"
    echo "Zipped $ZIP"
    echo "This zip is ad-hoc signed and not for publishing; use --publish."
  fi
else
  rm -f "$ZIP"
  drop_build_machine_rpaths "$APP/Contents/MacOS/Aftersweep"
  sign_app "$AFTERSWEEP_SIGN_IDENTITY"
  codesign --verify --deep --strict "$APP"

  # Notarize: Apple must answer Accepted.
  NOTARY_ZIP="dist/Aftersweep-$VERSION-notarize.zip"
  zip_app "$APP" "$NOTARY_ZIP"
  echo "Sending $NOTARY_ZIP to Apple for notarization (this can take a few minutes)…"
  xcrun notarytool submit "$NOTARY_ZIP" --keychain-profile "$AFTERSWEEP_NOTARY_PROFILE" --wait \
    --output-format json > dist/notary.json || true
  STATUS=$(plutil -extract status raw dist/notary.json 2>/dev/null || echo "no answer")
  if [[ $STATUS != Accepted ]]; then
    echo "Notarization failed: $STATUS." >&2
    if SUBMISSION=$(plutil -extract id raw dist/notary.json 2>/dev/null); then
      xcrun notarytool log "$SUBMISSION" --keychain-profile "$AFTERSWEEP_NOTARY_PROFILE" >&2 || true
    fi
    exit 1
  fi
  rm -f "$NOTARY_ZIP"
  xcrun stapler staple "$APP"
  check_publishable "$APP"

  # The signed app still starts as the agents' helper, and looks for nothing on the build Mac.
  HELPER_USAGE=$("$APP/Contents/MacOS/Aftersweep" --agent-trash --help) || HELPER_USAGE=
  [[ $HELPER_USAGE == "aftersweep-trash: "* ]] \
    || { echo "The signed app doesn't start as the agents' helper." >&2; exit 1; }
  LOAD_COMMANDS=$(otool -l "$APP/Contents/MacOS/Aftersweep")
  if grep -Eq 'path (/Applications/|/Library/Developer/)' <<<"$LOAD_COMMANDS"; then
    echo "The signed app still has a run path into the build Mac's developer tools." >&2; exit 1
  fi
  zip_app "$APP" "$ZIP"
  echo "Zipped $ZIP (Developer ID signed, notarized and stapled)"

  # The feed lists only this version: Sparkle needs only the newest one for full-zip updates.
  mkdir -p dist/feed
  cp "$ZIP" dist/feed/
  cp "$AFTERSWEEP_RELEASE_NOTES" "dist/feed/Aftersweep-$VERSION.md"
  "$SPARKLE_BIN/generate_appcast" --account "$SPARKLE_ACCOUNT" --download-url-prefix "$DOWNLOAD_PREFIX" \
    --embed-release-notes --maximum-versions 1 -o dist/feed/appcast.xml dist/feed
  # generate_appcast only warns when it can't sign (no key, or a key that isn't the app's), so check.
  grep -q "<sparkle:version>$BUILD_NUMBER</sparkle:version>" dist/feed/appcast.xml \
    && grep -q "<sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>" dist/feed/appcast.xml \
    && grep -q "url=\"${DOWNLOAD_PREFIX}Aftersweep-$VERSION.zip\"" dist/feed/appcast.xml \
    && grep -q 'sparkle:edSignature="' dist/feed/appcast.xml \
    || { echo "The feed doesn't describe a signed $VERSION ($BUILD_NUMBER); see dist/feed/appcast.xml." >&2; exit 1; }
  mv dist/feed/appcast.xml dist/appcast.xml
  echo "Wrote dist/appcast.xml for $VERSION ($BUILD_NUMBER), feed $FEED_URL"
fi
if [[ $INSTALL == 1 ]]; then
  rm -rf /Applications/Aftersweep.app
  cp -R "$APP" /Applications/
  echo "Installed to /Applications/Aftersweep.app"
fi
