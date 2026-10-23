#!/bin/sh
# Regenerate captures/boards only when the Mac is idle. Requires Screen Recording.
# --compact-only updates boards 11–13 without rewriting the existing boards.
# --layout-only updates the M5 boards 18–23 (layout, frame, legend, preflight, proof, export).
set -eu
cd "$(dirname "$0")/.."
MODE=all
case "${1-}" in --compact-only) MODE=compact ;; --layout-only) MODE=layout ;; "") ;; *) echo "Usage: $0 [--compact-only | --layout-only]" >&2; exit 64 ;; esac
swift build -c release
TMP=$(mktemp -d)
PID=""
cleanup() {
  if [ -n "$PID" ]; then kill "$PID" 2>/dev/null || true; fi
  rm -rf "$TMP"
}
trap cleanup EXIT HUP INT TERM
swiftc -O tools/winid.swift -o "$TMP/winid"
BIN=.build/release/CartographyConcept
mkdir -p "$TMP/cap" "$TMP/boards"
require_idle() {
  idle=$(ioreg -r -c IOHIDSystem | awk '/"HIDIdleTime"/ { print $NF / 1000000000; exit }')
  if ! awk -v idle="$idle" 'BEGIN { exit !(idle != "" && idle >= 120) }'; then
    echo "Capture paused: the Mac must be idle for at least 120 seconds. No new window/capture was started." >&2
    exit 75
  fi
}
cap() {
  state=$1; name=$2; shift 2
  require_idle
  "$BIN" --demo "$state" "$@" >"$TMP/$state.log" 2>&1 & PID=$!
  sleep 4
  require_idle
  window=$("$TMP/winid" "$PID")
  [ -n "$window" ] || { cat "$TMP/$state.log" >&2; echo "No owned concept window for $state" >&2; exit 1; }
  screencapture -x -o -l "$window" "$TMP/cap/$name.png"
  kill "$PID"; wait "$PID" 2>/dev/null || true; PID=""
  sleep 0.5
}
capsheet() {
  # screencapture -R is unreliable on this toolchain; capture the sheet window itself.
  state=$1; name=$2
  require_idle
  "$BIN" --demo "$state" >/dev/null 2>&1 & PID=$!
  sleep 4.5
  require_idle
  window=$("$TMP/winsheet" "$PID")
  [ -n "$window" ] || { echo "No owned concept sheet for $state" >&2; exit 1; }
  screencapture -x -o -l "$window" "$TMP/cap/$name.png"
  kill "$PID"; wait "$PID" 2>/dev/null || true; PID=""
  sleep 0.5
}
if [ "$MODE" = all ]; then
  for s in none thinking proposal question stale nodes bend catalog fetch imported processing terrain viewshed facilities derived elevation local; do cap "$s" "$s"; done
  for s in proposal catalog processing; do cap "$s" "$s-dark" --dark; done
  swiftc -O tools/winsheet.swift -o "$TMP/winsheet"
  # Sheet windows are captured directly; screencapture -R is unreliable on this toolchain.
  # Note: boards 15/16 callouts assume the old region capture; re-annotate if regenerated.
  for s in connect refresh; do capsheet "$s" "$s"; done
fi
if [ "$MODE" = layout ]; then
  swiftc -O tools/winsheet.swift -o "$TMP/winsheet"
  for s in layout frame legend preflight proof; do cap "$s" "$s"; done
  for s in export freeze; do capsheet "$s" "$s"; done
fi
if [ "$MODE" = all ] || [ "$MODE" = compact ]; then
  for width in 800 900 1100; do cap "compact-$width" "compact-$width" --size "${width}x500"; done
fi
if [ "$MODE" = compact ]; then
  python3 - "$TMP/boards.json" <<'PY'
import json, sys
from pathlib import Path
boards = json.loads(Path('tools/boards.json').read_text())
Path(sys.argv[1]).write_text(json.dumps([b for b in boards if b['image'].startswith('compact-')]))
PY
elif [ "$MODE" = layout ]; then
  python3 - "$TMP/boards.json" <<'PY'
import json, sys
from pathlib import Path
keep = ('layout', 'frame', 'legend', 'preflight', 'proof', 'export', 'freeze')
boards = json.loads(Path('tools/boards.json').read_text())
Path(sys.argv[1]).write_text(json.dumps([b for b in boards if b['image'].split('.')[0] in keep]))
PY
else
  cp tools/boards.json "$TMP/boards.json"
fi
swift tools/annotate.swift "$TMP/boards.json" "$TMP/cap" "$TMP/boards"
# Preserve unrelated artifacts, including on an interrupted capture pass.
for f in "$TMP"/cap/*.png; do sips -Z 1280 -s format jpeg -s formatOptions 82 "$f" --out "screenshots/$(basename "$f" .png).jpg" >/dev/null; done
for f in "$TMP"/boards/*.png; do sips -Z 2000 -s format jpeg -s formatOptions 85 "$f" --out "boards/$(basename "$f" .png).jpg" >/dev/null; done
echo "Updated screenshots/ and boards/"
