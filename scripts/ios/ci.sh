#!/usr/bin/env bash
# Stage 0 also works on an Xcode host with the simulator SDK but no runtime.
set -euo pipefail
cd "$(dirname "$0")/../../app/iOS"
xcodegen generate
for scheme in Reader Authoring; do
  xcodebuild -project BetterCartographyMobile.xcodeproj -scheme "$scheme" \
    -configuration Debug -destination 'generic/platform=iOS Simulator' \
    -derivedDataPath "$PWD/build" CODE_SIGNING_ALLOWED=NO build
  # Verify that both resources made it into the bundle, even on build-only runners.
  app="build/Build/Products/Debug-iphonesimulator/$scheme.app"
  plutil -lint "$app/PrivacyInfo.xcprivacy" "$app/en.lproj/Localizable.strings"
done
