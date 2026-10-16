#!/bin/sh
# Regenerates screenshots/ and boards/ from the concept app.
# Launches the app once per demo state; it briefly takes focus, so run it when the Mac is idle.
# Needs Screen Recording permission for the terminal.
set -e
cd "$(dirname "$0")/.."
swift build -c release
TMP=$(mktemp -d)
swiftc -O tools/winid.swift -o "$TMP/winid"
BIN=.build/release/CartographyConcept
mkdir -p "$TMP/cap" "$TMP/boards"
cap() {
  "$BIN" --demo "$1" $3 >/dev/null 2>&1 & PID=$!
  sleep 4
  screencapture -x -o -l "$("$TMP/winid")" "$TMP/cap/$2.png"
  kill $PID; sleep 0.5
}
for s in none thinking proposal question stale nodes bend catalog fetch imported processing terrain viewshed facilities derived; do
  cap "$s" "$s"
done
for s in proposal catalog processing; do cap "$s" "$s-dark" --dark; done
swift tools/annotate.swift tools/boards.json "$TMP/cap" "$TMP/boards"
rm -f screenshots/* boards/*
for f in "$TMP"/cap/*.png; do sips -Z 1280 -s format jpeg -s formatOptions 82 "$f" --out "screenshots/$(basename "$f" .png).jpg" >/dev/null; done
for f in "$TMP"/boards/*.png; do sips -Z 2000 -s format jpeg -s formatOptions 85 "$f" --out "boards/$(basename "$f" .png).jpg" >/dev/null; done
rm -rf "$TMP"
echo "Updated screenshots/ and boards/"
