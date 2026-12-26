#!/bin/bash
# macOS, Swift 6. Runs in-memory checks without launching the iOS app.
set -eu
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
xcrun swiftc -swift-version 6 -warnings-as-errors \
  runner/Setup/LocalRunner.swift runner/Setup/LocalControl.swift \
  runner/Tests/check.swift runner/Tests/control.swift -o "$work/check"
"$work/check"
