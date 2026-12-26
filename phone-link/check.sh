#!/bin/sh
# Run on a Mac with Xcode. No signing, app launch or capture.
set -eu
cd "$(dirname "$0")"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

xcrun --sdk iphoneos swiftc -swift-version 6 -warnings-as-errors \
    -target arm64-apple-ios17.0 -emit-library ./*.swift -o "$out/probe.dylib"
xcrun --sdk macosx swiftc -swift-version 6 -warnings-as-errors \
    -target "$(uname -m)-apple-macos14.0" ./*.swift tests/*.swift -o "$out/check"
"$out/check"
