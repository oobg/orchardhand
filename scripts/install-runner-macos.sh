#!/bin/bash
# Build, sign and install the WebDriverAgent runner from a Mac with Xcode.
#
# Run this yourself: signing uses the Apple account you added in Xcode and your
# login keychain. The script never asks for an Apple ID, password or code.
#
#   scripts/install-runner-macos.sh prepare <bundle-id>   download WDA, open it in Xcode
#   scripts/install-runner-macos.sh install               build, sign, install
#   scripts/install-runner-macos.sh build-unsigned        unsigned build (used by CI)
set -euo pipefail

WDA_TAG=v16.15.3
WDA_TAG_FILE=.orchardhand-wda-tag
# WebDriverAgent has no authentication and listens on every network by default.
PATCH=$(cd "$(dirname "$0")/.." && pwd)/runner/tailscale-only.patch
VERSION="$WDA_TAG $(shasum -a 256 < "$PATCH" | cut -c1-12)"
WORK=${OHAND_WORK_DIR:-"$HOME/.orchardhand/build"}
SRC="$WORK/WebDriverAgent"
PROJECT="$SRC/WebDriverAgent.xcodeproj"
DERIVED="$WORK/derived"
APP="$DERIVED/Build/Products/Debug-iphoneos/WebDriverAgentRunner-Runner.app"
LOG="$WORK/xcodebuild.log"

die() { echo "error: $*" >&2; exit 1; }

fetch() {
  mkdir -p "$WORK"
  if [ -e "$SRC" ]; then
    [ "$(cat "$SRC/$WDA_TAG_FILE" 2>/dev/null)" = "$VERSION" ] ||
      die "$SRC exists but is not the expected version. Move it away and retry."
    return
  fi
  git -c advice.detachedHead=false clone -q --depth 1 --branch "$WDA_TAG" \
    https://github.com/appium/WebDriverAgent "$SRC"
  git -C "$SRC" apply "$PATCH"
  echo "$VERSION" > "$SRC/$WDA_TAG_FILE"
}

build() {
  echo "Building. Full log: $LOG"
  xcodebuild build-for-testing -project "$PROJECT" -scheme WebDriverAgentRunner \
    -derivedDataPath "$DERIVED" "$@" > "$LOG" 2>&1 ||
    { grep -E 'error:' "$LOG" | sort -u | head -20 >&2; die "xcodebuild failed"; }
}

# iOS must load XCTest from the mounted developer disk image, not from copies
# inside the app. WebDriverAgentLib lives in PlugIns/ and is not touched.
strip_frameworks() { rm -rf "$APP/Frameworks"; }

case "${1:-}" in
  prepare)
    id=${2:-}
    [[ "$id" =~ ^[A-Za-z0-9.-]+$ ]] || die "usage: $0 prepare <bundle-id, e.g. com.example.ohand>"
    fetch
    sed -i '' "s/com\.facebook\.WebDriverAgentRunner/$id/g" "$PROJECT/project.pbxproj"
    open "$PROJECT"
    echo "In Xcode: target WebDriverAgentRunner > Signing & Capabilities >"
    echo "check 'Automatically manage signing' and choose your Team."
    echo "Then run: $0 install"
    ;;
  build-unsigned)
    fetch
    build -destination generic/platform=iOS CODE_SIGNING_ALLOWED=NO
    strip_frameworks
    echo "$APP"
    ;;
  install)
    [ -d "$PROJECT" ] || die "run '$0 prepare <bundle-id>' first"
    team=$(sed -nE 's/.*DEVELOPMENT_TEAM = "?([A-Z0-9]{10})"?;.*/\1/p' "$PROJECT/project.pbxproj" | sort -u)
    [ -n "$team" ] || die "no Team is selected in Xcode yet"
    [ "$(wc -l <<< "$team")" -eq 1 ] || die "more than one Team is selected in the Xcode project"

    json=$(mktemp); trap 'rm -f "$json"' EXIT
    xcrun devicectl list devices --json-output "$json" > /dev/null
    devices=$(/usr/bin/python3 -I -c '
import json, sys
for d in json.load(open(sys.argv[1]))["result"]["devices"]:
    h = d.get("hardwareProperties", {})
    if h.get("platform") == "iOS" and d.get("connectionProperties", {}).get("transportType") == "wired":
        print(h["udid"])' "$json")
    [ -n "$devices" ] || die "no iPhone is connected by cable"
    [ "$(wc -l <<< "$devices")" -eq 1 ] || die "connect only one iPhone"

    build -destination "id=$devices" -allowProvisioningUpdates \
      -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$team"
    identity=$(codesign -dvv "$APP" 2>&1 | sed -n 's/^Authority=//p' | head -1)
    [ -n "$identity" ] || die "the built app is not signed"
    strip_frameworks
    codesign --force --sign "$identity" \
      --preserve-metadata=identifier,entitlements,flags --generate-entitlement-der "$APP"
    codesign --verify --deep --strict "$APP"
    xcrun devicectl device install app --device "$devices" "$APP" > "$WORK/install.log" 2>&1 ||
      die "install failed, see $WORK/install.log"
    echo "Installed: $(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$APP/Info.plist")"
    ;;
  *) sed -n '2,10p' "$0"; exit 2 ;;
esac
