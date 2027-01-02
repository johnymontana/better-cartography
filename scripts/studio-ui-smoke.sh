#!/usr/bin/env bash
# App-hosted Studio journeys, separate from the MacSmoke release checks.
set -euo pipefail
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/cartography-studio.XXXXXXXX)
echo "Studio evidence: $root"
# Keep a real installed-profile attempt separate from manual and scripted
# journeys. The marker is private to this QA root and this one invocation.
case ${1:-} in
  "") ;;
  --installed-local)
    touch "$root/RunInstalledLocal"
    set -- -only-testing:StudioSmokeTests/StudioSmokeTests/testStudioPublication
    ;;
  --scenes|--measure-scenes)
    touch "$root/RunScenes"
    if [[ $1 == --measure-scenes ]]; then
        touch "$root/MeasureOrbit"
    fi
    set -- -only-testing:StudioSmokeTests/StudioSmokeTests/testStudioTerrainScenes
    ;;
  *) echo "Usage: $0 [--installed-local|--scenes|--measure-scenes]" >&2; exit 2 ;;
esac
xcodegen generate --spec project-smoke.yml
xcodebuild test -project BetterCartographySmoke.xcodeproj -scheme StudioSmoke \
  -configuration Debug -destination 'platform=macOS' -derivedDataPath build \
  -resultBundlePath "$root/Studio.xcresult" -parallel-testing-enabled NO \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  CARTO_SMOKE_ROOT="$root" CARTO_SMOKE_ID="${CARTO_SMOKE_ID:-$(uuidgen)}" "$@"
xcrun xcresulttool get test-results summary --path "$root/Studio.xcresult" > "$root/summary.json"
python3 - "$root" <<'PY'
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
summary = json.loads((root / "summary.json").read_text())
installed = (root / "RunInstalledLocal").exists()
scenes = (root / "RunScenes").exists()
if (summary["result"] != "Passed" or summary["passedTests"] < (1 if installed or scenes else 64)
        or summary["failedTests"] or summary["skippedTests"]):
    sys.exit("Studio checks did not pass")
states = ("publication-local",) if installed else (
              "routes-empty", "routes-prior",
              "district-rates", "district-legend", "district-proof", "trail-grid", "trail-contours", "trail-mask", "trail-plate", "trail-print",
              "publication-parked", "publication-title", "publication-preflight", "draft-800", "draft-1100", "draft-1280", "stroke-light", "stroke-dark", "stroke-contrast", "stroke-compact",
              "welcome", "welcome-compact", "help", "missing-recent", "file-original", "file-copy", "command-labels",
              "activity-detail", "activity-proof", "layers", "layers-compact", "map-selection", "map-compact",
              "table-filter", "table-clear", "symbol-refusal", "symbol-passes", "scope-name", "scope-selected",
              "calculate", "join-duplicate", "join-review")
if not installed:
    scene_states = ("scene-create", "scene-summary", "scene-preview", "scene-appearance", "scene-orbit", "scene-detail", "scene-focus")
    states = scene_states if scenes else states + scene_states
if (root / "MeasureOrbit").exists():
    times = json.loads((root / "preview-times.json").read_text())
    def summarize(label, values):
        samples = sorted(values)
        if not samples or not all(isinstance(x, (int, float)) and x > 0 for x in samples):
            sys.exit(f"Incomplete preview timings for {label}")
        p50 = samples[(len(samples) - 1) // 2]
        p95 = samples[(95 * len(samples) - 1) // 100]
        print(f"Debug {label}  n={len(samples)}  p50={p50:.2f} ms  p95={p95:.2f} ms")

    if len(times["warmReadAndRenderMS"]) != 10:
        sys.exit("Expected ten warm scene reads")
    summarize("960 × 640 read and render", times["warmReadAndRenderMS"])
    for phase, key, size in (("sequentialOrbitMS", "orbit", "960 × 640"),
                             ("hdOrbitMS", "hdOrbit", "1920 × 1080 with four markers")):
        measurements = times[key]
        samples = times[phase]
        if (len(measurements["rendererMS"]) != len(samples)
                or measurements["framesByBackend"] != {"Metal compute": len(samples)}
                or measurements["warnings"] or measurements["peakFrameAndSolveBytes"] <= 0):
            sys.exit(f"Missing or mixed Metal measurements for {size}")
        summarize(f"{size} orbit through image and pick", samples)
        summarize(f"{size} renderer", measurements["rendererMS"])
        print(f"Frame and solve budget {measurements['peakFrameAndSolveBytes']:,} bytes, excluding presentation")
for state in states:
    path = root / f"studio-{state}.png"
    if not path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Invalid screenshot {path}")
PY
