#!/bin/sh
# Builds the concept and launches it as a minimal .app bundle.
set -e
cd "$(dirname "$0")"
swift build -c release
APP=.build/CartographyConcept.app
mkdir -p "$APP/Contents/MacOS"
cp .build/release/CartographyConcept "$APP/Contents/MacOS/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>CartographyConcept</string>
<key>CFBundleIdentifier</key><string>dev.bettercartography.concept</string>
<key>CFBundleName</key><string>Better Cartography Concept</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSMinimumSystemVersion</key><string>26.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
open "$APP"
