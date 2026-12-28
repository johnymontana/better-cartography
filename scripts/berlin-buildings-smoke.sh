#!/usr/bin/env bash
# Temporary opt-in for the disposable GitHub Mac runner. No developer machine.
set -euo pipefail
if [[ "${GITHUB_ACTIONS:-}" != true || "${RUNNER_OS:-}" != macOS ||
      "${GITHUB_REPOSITORY:-}" != johnymontana/better-cartography ||
      "${GITHUB_REF:-}" != refs/heads/codex/mac-ui-smoke/m8-1139-berlin-buildings ]]; then
  echo "Refusing live access outside the dedicated Berlin CI branch." >&2
  exit 1
fi
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/better-cartography-berlin.XXXXXXXX)
evidence="$root/evidence"
mkdir "$evidence" "$root/home"
echo "Isolated Mac smoke. Live public Overture Buildings at 13.39,52.51,13.40,52.52 only." | tee "$evidence/smoke.log"
echo "evidence=$evidence" >> "$GITHUB_OUTPUT"
spec="BerlinSmoke-$(uuidgen).yml"
trap 'rm -f -- "$spec"' EXIT

# Only this test is compiled. The app target, test host and workflow are unchanged.
python3 - "$root" "$spec" <<'PY'
from pathlib import Path
import runpy
import shutil
import sys

root = Path(sys.argv[1])
source = Path("project-smoke.yml").read_text()
original = "    sources: [MacSmokeTests]"
config = "    test:\n      config: Debug\n"
if source.count(original) != 1 or source.count(config) != 1:
    sys.exit("Unexpected smoke spec")
source = source.replace(original, "    sources: [../scripts/BerlinBuildingsSmoke.swift]")
source = source.replace(config, config + f"""      environmentVariables:
        HOME: "{root}/home"
        CFFIXED_USER_HOME: "{root}/home"
        CARTO_LIVE_BERLIN_1139: "overture.buildings@2026-12-16.0"
""")
Path(sys.argv[2]).write_text(source)

# PR #1139 loads, but never installs, DuckDB httpfs. Keep the official signed
# binaries and their pinned hashes separate from the QA evidence and saved map.
preview = runpy.run_path("../scripts/package-preview.py")
target = root / "home/.duckdb/extensions" / ("v" + preview["DUCKDB_VERSION"]) / "osx_arm64"
target.mkdir(parents=True)
for name in ("spatial", "httpfs"):
    extension = preview["official_extension"](name)
    shutil.copyfile(extension, target / extension.name)
PY

xcodegen generate --spec "$spec"
result="$root/Berlin.xcresult"
status=0
xcodebuild test -project BetterCartographySmoke.xcodeproj -scheme MacSmoke \
  -configuration Debug -destination 'platform=macOS' -derivedDataPath build \
  -only-testing:MacSmokeTests/BerlinBuildingsSmoke/testBuildingsAddSaveReopen \
  -resultBundlePath "$result" -parallel-testing-enabled NO \
  -test-timeouts-enabled YES -default-test-execution-time-allowance 900 \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  CARTO_SMOKE_ROOT="$root" CARTO_SMOKE_ID="$(uuidgen)" || status=$?
if [[ ! -d "$result" ]]; then
  echo "Missing Berlin XCTest result bundle." | tee -a "$evidence/smoke.log"
  exit 1
fi
xcrun xcresulttool get test-results summary --path "$result" > "$evidence/summary.json"
if [[ $status -ne 0 ]]; then
  echo "Berlin xcodebuild failed ($status)." | tee -a "$evidence/smoke.log"
  exit "$status"
fi
python3 - "$evidence" <<'PY'
import json
from pathlib import Path
import struct
import sys

evidence = Path(sys.argv[1])
summary = json.loads((evidence / "summary.json").read_text())
if (summary.get("result") != "Passed" or summary.get("passedTests") != 1
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected just the passing Berlin Buildings test, no skipped or failed tests.")
if "Verified Berlin Buildings 2026-12-16.0, 387 unique IDs" not in (evidence / "smoke.log").read_text():
    sys.exit("Missing verified reopen receipt")
for name in ("berlin-plan", "berlin-added", "berlin-reopened-metal"):
    data = (evidence / f"{name}.png").read_bytes()
    if (len(data) < 1024 or not data.startswith(b"\x89PNG\r\n\x1a\n")
            or min(struct.unpack(">II", data[16:24])) < 100 or data[-8:-4] != b"IEND"):
        sys.exit(f"Invalid or empty {name}.png")
print("Verified plan, completed job and reopened Metal canvas.")
PY
