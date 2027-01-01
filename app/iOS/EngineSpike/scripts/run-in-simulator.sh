#!/usr/bin/env bash
# Run the iOS engine spike in a simulator without opening the Simulator app:
# boot the device, install the built app, launch it with arguments, wait for its
# verdict line on stdout, take a screenshot, and stop it again.
#
#   run-in-simulator.sh [options] [-- <app arguments>]
#
#   --device <name|udid>   default "iPhone 17 Pro" (any available device of the installed runtime)
#   --app <path.app>       default app/build/ios-spike/Build/Products/Debug-iphonesimulator/EngineSpike.app
#   --host-only            run the build without the engine (project-host-only.yml), default
#                          app/build/ios-spike-hostonly/Build/Products/Debug-iphonesimulator/
#                          EngineSpikeHostOnly.app. Its verdict is "SPIKE host-only-stub
#                          first-frame" and proves nothing about the engine
#   --out <dir>            where stdout.txt, stderr.txt, screen.png and oslog.txt go;
#                          default app/build/ios-spike-run/<device>-<time>
#   --timeout <seconds>    how long to wait for the verdict, default 180
#   --settle <seconds>     pause between the verdict and the screenshot, default 2
#   --script               the app arguments include --tour or --save-roundtrip: after the
#                          first frame, wait (within the same timeout) for "SPIKE script done"
#   --shot-on <ERE>        take a screenshot each time the app prints a new line matching this
#                          extended regular expression: shot-01.png, shot-02.png, … with the
#                          lines in shots.txt (for the stops of --tour: 'SPIKE tour stop')
#   --keep-running         leave the app running afterwards
#   --shutdown             shut the device down afterwards, if this script booted it
#
# App arguments: --sample tetons|vector|empty, --extent minx,miny,maxx,maxy, --probe,
# --skip-runtime-init, --exit-after <seconds>, --overlay full|compact|off, --tour,
# --tour-hold <seconds>, --save-roundtrip.
#
# Exit status: 0 the app printed "SPIKE first-frame ok <ms>" (and, with --script, "SPIKE
# script done ok"); 1 it printed "SPIKE error <text>" first; 3 no verdict (or, with
# --script, no "SPIKE script done") within the timeout; 4 the app exited (or crashed)
# without a verdict; 5 the scripted steps ended with "SPIKE script done FAIL"; 2 usage or
# set-up error.
#
# Also written to the output directory: memory.txt, the Mac's `footprint` of the app's
# process just before it is stopped (a simulator process is a process of the Mac).
#
# The output directory must be one CoreSimulator can write: it opens the redirected
# stdout itself, and for a directory it cannot reach it creates no file and reports
# nothing (seen with a session directory under /private/tmp). Keep it under the
# checkout, as the default is.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)

DEVICE="iPhone 17 Pro"
APP=""
HOST_ONLY=0
OUT=""
TIMEOUT=180
SETTLE=2
KEEP_RUNNING=0
SHUTDOWN=0
SCRIPT=0
SHOT_ON=""

fail() { echo "run-in-simulator.sh: $*" >&2; exit 2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --device) DEVICE="$2"; shift 2 ;;
    --app) APP="$2"; shift 2 ;;
    --host-only) HOST_ONLY=1; shift ;;
    --out) OUT="$2"; shift 2 ;;
    --timeout) TIMEOUT="$2"; shift 2 ;;
    --settle) SETTLE="$2"; shift 2 ;;
    --script) SCRIPT=1; shift ;;
    --shot-on) SHOT_ON="$2"; shift 2 ;;
    --keep-running) KEEP_RUNNING=1; shift ;;
    --shutdown) SHUTDOWN=1; shift ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    --) shift; break ;;
    *) fail "unknown option $1 (app arguments go after --)" ;;
  esac
done

if [ -z "$APP" ]; then
  if [ "$HOST_ONLY" = 1 ]; then
    APP="$ROOT/app/build/ios-spike-hostonly/Build/Products/Debug-iphonesimulator/EngineSpikeHostOnly.app"
  else
    APP="$ROOT/app/build/ios-spike/Build/Products/Debug-iphonesimulator/EngineSpike.app"
  fi
fi
[ -f "$APP/Info.plist" ] || fail "no built app at $APP (build it first; see app/project-ios-spike.yml)"
BUNDLE_ID=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Info.plist")
EXECUTABLE=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP/Info.plist")
case "$BUNDLE_ID" in
  *.hostonly) VERDICT='^SPIKE host-only-stub first-frame ' ;;
  *) VERDICT='^SPIKE first-frame ok ' ;;
esac

# Name or UDID → "udid state name" of an available device.
resolved=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
wanted = sys.argv[1]
for runtime, devices in sorted(json.load(sys.stdin)["devices"].items(), reverse=True):
    for device in devices:
        if wanted in (device["udid"], device["name"]):
            print(device["udid"], device["state"], device["name"])
            sys.exit(0)
sys.exit(1)
' "$DEVICE") || fail "no available simulator device named $DEVICE (xcrun simctl list devices available)"
UDID=${resolved%% *}
rest=${resolved#* }
STATE=${rest%% *}
NAME=${rest#* }

if [ -z "$OUT" ]; then
  OUT="$ROOT/app/build/ios-spike-run/$(echo "$NAME" | tr -c 'A-Za-z0-9\n' '-')-$(date +%H%M%S)"
fi
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
rm -f "$OUT/stdout.txt" "$OUT/stderr.txt" "$OUT/screen.png" "$OUT/oslog.txt" "$OUT/memory.txt" "$OUT/shots.txt" "$OUT"/shot-*.png
: > "$OUT/.started"

echo "device   $NAME ($UDID), was $STATE"
BOOTED_HERE=0
if [ "$STATE" != "Booted" ]; then
  # `simctl boot` starts the device without the Simulator app: nothing appears on screen.
  xcrun simctl boot "$UDID"
  BOOTED_HERE=1
fi
# Returns once the device has finished booting.
xcrun simctl bootstatus "$UDID" > "$OUT/bootstatus.txt" 2>&1

echo "install  $APP"
xcrun simctl install "$UDID" "$APP"

echo "launch   $BUNDLE_ID $*"
STARTED=$(date +%s)
# The redirected files are appended to, not truncated: they were removed above.
launched=$(xcrun simctl launch --terminate-running-process \
  --stdout="$OUT/stdout.txt" --stderr="$OUT/stderr.txt" "$UDID" "$BUNDLE_ID" "$@")
APP_PID=${launched##*: }
echo "pid      $APP_PID"

# 0 or 1 once the app has printed its verdict line, else the status given.
verdict() {
  local first
  first=$(grep -m 1 -E "$VERDICT|^SPIKE error " "$OUT/stdout.txt" 2>/dev/null || true)
  if [ -z "$first" ]; then
    echo "$1"
  elif grep -qE "$VERDICT" <<< "$first"; then
    echo 0
  else
    echo 1
  fi
}
# --shot-on: one screenshot per new matching line of stdout.
shots=0
take_shots() {
  [ -n "$SHOT_ON" ] || return 0
  local matched line
  matched=$(grep -cE "$SHOT_ON" "$OUT/stdout.txt" 2>/dev/null || true)
  while [ "${matched:-0}" -gt "$shots" ]; do
    shots=$((shots + 1))
    line=$(grep -E "$SHOT_ON" "$OUT/stdout.txt" | sed -n "${shots}p")
    name=$(printf 'shot-%02d.png' "$shots")
    if xcrun simctl io "$UDID" screenshot "$OUT/$name" > /dev/null 2>&1; then
      printf '%s\t%s\n' "$name" "$line" >> "$OUT/shots.txt"
      echo "shot     $name  $line"
    else
      echo "shot     FAILED for: $line"
    fi
  done
}
status=3
deadline=$((STARTED + TIMEOUT))
while [ "$(date +%s)" -lt "$deadline" ]; do
  take_shots
  status=$(verdict 3)
  if [ "$status" = 0 ] && [ "$SCRIPT" = 1 ]; then
    # The first frame is there; the scripted steps end with their own line.
    done_line=$(grep -m 1 -E '^SPIKE script done ' "$OUT/stdout.txt" 2>/dev/null || true)
    case "$done_line" in
      "SPIKE script done ok"*) take_shots; break ;;
      "SPIKE script done "*) take_shots; status=5; break ;;
    esac
    if ! kill -0 "$APP_PID" 2>/dev/null; then status=4; break; fi
    status=3
    sleep 0.3
    continue
  fi
  [ "$status" != 3 ] && break
  # A simulator process is a process of this Mac. Read stdout once more after it
  # has gone: --exit-after ends the app right after its verdict.
  if ! kill -0 "$APP_PID" 2>/dev/null; then
    status=$(verdict 4)
    break
  fi
  sleep 0.5
done
if [ ! -f "$OUT/stdout.txt" ]; then
  echo "run-in-simulator.sh: CoreSimulator created no $OUT/stdout.txt; choose an --out directory under the checkout" >&2
fi

sleep "$SETTLE"
if xcrun simctl io "$UDID" screenshot "$OUT/screen.png" > /dev/null 2>&1; then
  echo "screen   $OUT/screen.png"
else
  echo "screen   FAILED: xcrun simctl io $UDID screenshot"
fi
# The same lines go to the unified log (subsystem of the engine-linked app's bundle id).
elapsed=$(( $(date +%s) - STARTED + 5 ))
xcrun simctl spawn "$UDID" log show --last "${elapsed}s" --style compact \
  --predicate 'subsystem == "com.bettercartography.spike.ios-engine"' > "$OUT/oslog.txt" 2>/dev/null || true

# The Mac's accounting of the app's process: current and peak physical footprint.
if kill -0 "$APP_PID" 2>/dev/null; then
  {
    echo "footprint of pid $APP_PID ($BUNDLE_ID on $NAME), $(date -u +%Y-%m-%dT%H:%M:%SZ); SIMULATOR process on this Mac"
    footprint "$APP_PID" 2>&1 | sed -n '1,12p' || true
  } > "$OUT/memory.txt"
  echo "memory   $OUT/memory.txt: $(grep -m 1 -oE 'Footprint: [0-9.]+ [A-Za-z]+' "$OUT/memory.txt" || echo 'no footprint line') now (the app prints its own peak: SPIKE memory …)"
fi

if [ "$status" = 4 ]; then
  # A crash report takes a few seconds to be written.
  report=$(find "$HOME/Library/Logs/DiagnosticReports" -maxdepth 1 -name "$EXECUTABLE-*.ips" -newer "$OUT/.started" 2>/dev/null | sort | tail -n 1)
  if [ -n "$report" ]; then echo "crash    $report"; else echo "crash    no report yet under ~/Library/Logs/DiagnosticReports"; fi
fi
if [ "$KEEP_RUNNING" = 0 ]; then
  xcrun simctl terminate "$UDID" "$BUNDLE_ID" > /dev/null 2>&1 || true
fi
if [ "$SHUTDOWN" = 1 ] && [ "$BOOTED_HERE" = 1 ]; then
  xcrun simctl shutdown "$UDID"
  echo "device   shut down"
fi

echo "stdout   $OUT/stdout.txt"
[ -f "$OUT/stdout.txt" ] && sed 's/^/  | /' "$OUT/stdout.txt"
if [ -s "$OUT/stderr.txt" ]; then
  echo "stderr   $OUT/stderr.txt ($(wc -l < "$OUT/stderr.txt" | tr -d ' ') lines; the last 20:)"
  tail -n 20 "$OUT/stderr.txt" | sed 's/^/  | /'
fi
case "$status" in
  0) case "$BUNDLE_ID" in
       *.hostonly) echo "verdict  host-only stand-in ran, NOT a render proof: $(grep -m 1 -E "$VERDICT" "$OUT/stdout.txt")" ;;
       *) echo "verdict  ok: $(grep -m 1 -E "$VERDICT" "$OUT/stdout.txt")$([ "$SCRIPT" = 1 ] && echo "; $(grep -m 1 '^SPIKE script done ' "$OUT/stdout.txt")")" ;;
     esac ;;
  1) echo "verdict  FAILED: $(grep -m 1 '^SPIKE error ' "$OUT/stdout.txt")" ;;
  3) echo "verdict  none within ${TIMEOUT}s$([ "$SCRIPT" = 1 ] && echo " (or no 'SPIKE script done')")" ;;
  4) echo "verdict  the app exited without one" ;;
  5) echo "verdict  FAILED in the scripted steps: $(grep '^SPIKE error ' "$OUT/stdout.txt" | tail -n 1)" ;;
esac
exit "$status"
