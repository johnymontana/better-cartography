#!/usr/bin/env bash
# Stage the build inputs of the iOS engine spike into
# app/iOS/EngineSpike/BuildInputs (gitignored). Run it before `xcodegen generate
# --spec project-ios-spike.yml`, and again whenever the engine's iOS slice or the
# native prefix is rebuilt.
#
#   Samples/Tetons.bcarto      the Mac app's bundled sample (relief, vectors, labels),
#                              copied from app/build/SampleResources/Samples
#   Samples/Vector.bcarto      Natural Earth 1:110m vectors, no terrain, made with the
#                              host `carto` CLI; skipped when the CLI or the fixtures
#                              are absent
#   EngineRuntime/gdal, proj   GDAL's data files and PROJ's proj.db from the iOS native
#                              prefix: what initializeBundledRuntime requires
#   NativeLink.xcconfig        how the app links GDAL, PROJ and the rest, and the SDK
#                              libraries rustc named (see Config/EngineSpike.xcconfig)
#
# Options (each also has an environment default):
#   --tetons <Tetons.bcarto>   default $CARTO_TETONS_SAMPLE or app/build/SampleResources/Samples/Tetons.bcarto
#   --carto <carto>            default $CARTO_CLI or engine/target/{release,debug}/carto
#   --natural-earth <dir>      default $NATURAL_EARTH_DIR or testdata/natural-earth
#   --prefix-root <dir>        default $CARTO_IOS_PREFIX_ROOT or deps/ios/out/prefix
#   --xcframework <path>       default app/Packages/CartoEngine/CartoEngineFFI.xcframework
#   --strict                   exit 1 when anything the engine-linked app needs is missing
#                              (by default only when there is no sample at all)
#   CARTO_IOS_EXTRA_LDFLAGS    appended to the link flags of both SDKs
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
OUT=$(cd "$HERE/.." && pwd)/BuildInputs

TETONS="${CARTO_TETONS_SAMPLE:-$ROOT/app/build/SampleResources/Samples/Tetons.bcarto}"
CARTO="${CARTO_CLI:-}"
NATURAL_EARTH="${NATURAL_EARTH_DIR:-$ROOT/testdata/natural-earth}"
PREFIX_ROOT="${CARTO_IOS_PREFIX_ROOT:-$ROOT/deps/ios/out/prefix}"
XCFRAMEWORK="$ROOT/app/Packages/CartoEngine/CartoEngineFFI.xcframework"
STRICT=0

while [ $# -gt 0 ]; do
  case "$1" in
    --tetons) TETONS="$2"; shift 2 ;;
    --carto) CARTO="$2"; shift 2 ;;
    --natural-earth) NATURAL_EARTH="$2"; shift 2 ;;
    --prefix-root) PREFIX_ROOT="$2"; shift 2 ;;
    --xcframework) XCFRAMEWORK="$2"; shift 2 ;;
    --strict) STRICT=1; shift ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    *) echo "stage-inputs.sh: unknown option $1" >&2; exit 2 ;;
  esac
done

note() { printf '%s\n' "$*"; }
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }

mkdir -p "$OUT/Samples" "$OUT/EngineRuntime"
SOURCES="$OUT/Samples/SOURCES.txt"
: > "$SOURCES"
missing=0

# ---------------------------------------------------------------- Tetons sample
if [ -f "$TETONS/manifest.json" ] && [ -f "$TETONS/project.json" ] && [ -f "$TETONS/data.duckdb" ]; then
  rsync -a --delete "$TETONS/" "$OUT/Samples/Tetons.bcarto/"
  # The reviewed source credits travel with the sample, as in the Mac bundle.
  for extra in Notices.txt sources.json derived.json; do
    [ -f "$TETONS/../$extra" ] && cp "$TETONS/../$extra" "$OUT/Samples/$extra"
  done
  {
    echo "Tetons.bcarto: copied from $TETONS"
    echo "  project.json sha256 $(sha "$TETONS/project.json")"
    echo "  data.duckdb  sha256 $(sha "$TETONS/data.duckdb")"
    [ -f "$TETONS/../build-key.txt" ] && echo "  build key $(cat "$TETONS/../build-key.txt")"
  } >> "$SOURCES"
  note "Tetons.bcarto   staged from $TETONS"
else
  rm -rf "$OUT/Samples/Tetons.bcarto"
  echo "Tetons.bcarto: NOT STAGED, no package at $TETONS" >> "$SOURCES"
  note "Tetons.bcarto   MISSING: no package at $TETONS (build the Mac app's samples with 'make app', or pass --tetons)"
  missing=1
fi

# ---------------------------------------------------------------- Vector sample
if [ -z "$CARTO" ]; then
  for candidate in "$ROOT/engine/target/release/carto" "$ROOT/engine/target/debug/carto"; do
    if [ -x "$candidate" ]; then CARTO="$candidate"; break; fi
  done
fi
NE_FILES="ne_110m_admin_0_countries ne_110m_lakes ne_110m_rivers_lake_centerlines ne_110m_populated_places"
vector_skip=""
if [ -z "$CARTO" ] || [ ! -x "$CARTO" ]; then
  vector_skip="no host carto CLI (build it with 'cargo build --workspace --bin carto' in engine/, or pass --carto)"
else
  for f in $NE_FILES; do
    file="$NATURAL_EARTH/$f.geojson"
    if [ ! -f "$file" ]; then
      vector_skip="Natural Earth fixture $file is absent (testdata/fetch.sh, or pass --natural-earth)"
      break
    fi
    # The fixtures are pinned (#546): refuse a file that is not the recorded one.
    expected=$(awk -v name="$f.geojson" '$2 == name { print $1 }' "$ROOT/testdata/natural-earth.sha256")
    if [ -z "$expected" ] || [ "$(sha "$file")" != "$expected" ]; then
      vector_skip="$file does not match testdata/natural-earth.sha256"
      break
    fi
  done
fi
if [ -z "$vector_skip" ]; then
  package="$OUT/Samples/Vector.bcarto"
  rm -rf "$package"
  "$CARTO" new "$package" --name "Vector sample" --crs EPSG:8857 > /dev/null
  for f in $NE_FILES; do
    "$CARTO" add "$package" "$NATURAL_EARTH/$f.geojson" > /dev/null
  done
  {
    echo "Vector.bcarto: made with $CARTO ($("$CARTO" --version))"
    echo "  carto sha256 $(sha "$CARTO")"
    carto_root=$(cd "$(dirname "$CARTO")/../../.." 2>/dev/null && pwd) || carto_root=""
    if [ -n "$carto_root" ] && commit=$(git -C "$carto_root" rev-parse HEAD 2>/dev/null); then
      echo "  from the checkout $carto_root at $commit$(git -C "$carto_root" diff --quiet HEAD -- engine 2>/dev/null || echo ' (engine/ modified)')"
    fi
    echo "  new --crs EPSG:8857, then add of Natural Earth 1:110m: $NE_FILES"
    echo "  fixtures from $NATURAL_EARTH, each equal to testdata/natural-earth.sha256"
    echo "  project.json sha256 $(sha "$package/project.json")"
  } >> "$SOURCES"
  note "Vector.bcarto   made with $CARTO"
else
  rm -rf "$OUT/Samples/Vector.bcarto"
  echo "Vector.bcarto: NOT STAGED, $vector_skip" >> "$SOURCES"
  note "Vector.bcarto   SKIPPED: $vector_skip"
fi

# ---------------------------------------------------------------- Engine runtime data
# GDAL's data files and proj.db do not depend on the architecture: take them from
# whichever iOS prefix has them. proj.db must be the one built with the linked PROJ.
runtime_prefix=""
for sdk in iphonesimulator-arm64 iphoneos-arm64; do
  if [ -f "$PREFIX_ROOT/$sdk/share/proj/proj.db" ] && [ -f "$PREFIX_ROOT/$sdk/share/gdal/gdalvrt.xsd" ]; then
    runtime_prefix="$PREFIX_ROOT/$sdk"
    break
  fi
done
rm -rf "$OUT/EngineRuntime/gdal" "$OUT/EngineRuntime/proj"
if [ -n "$runtime_prefix" ]; then
  rsync -a --delete "$runtime_prefix/share/gdal/" "$OUT/EngineRuntime/gdal/"
  rsync -a --delete "$runtime_prefix/share/proj/" "$OUT/EngineRuntime/proj/"
  # The app shows the first line of STAGED.txt. The versions come from the record
  # deps/ios/build-native.sh leaves in the prefix, when there is one.
  versions=$(python3 - "$runtime_prefix/share/carto-native/build-info.json" <<'PY' 2>/dev/null || true
import json, sys
with open(sys.argv[1]) as f:
    sources = json.load(f)["sources"]
print("PROJ %s, GDAL %s, " % (sources["proj"]["version"], sources["gdal"]["version"]))
PY
)
  {
    echo "${versions}proj.db sha256 $(sha "$OUT/EngineRuntime/proj/proj.db"), $(find "$OUT/EngineRuntime/gdal" -type f | wc -l | tr -d ' ') GDAL data files"
    echo "staged from $runtime_prefix/share on $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  } > "$OUT/EngineRuntime/STAGED.txt"
  note "EngineRuntime   gdal/ and proj/ staged from $runtime_prefix/share"
else
  echo "NOT STAGED: no share/proj/proj.db and share/gdal/gdalvrt.xsd under $PREFIX_ROOT/<sdk>-arm64" > "$OUT/EngineRuntime/STAGED.txt"
  note "EngineRuntime   MISSING: no share/proj/proj.db and share/gdal/gdalvrt.xsd under $PREFIX_ROOT/{iphonesimulator,iphoneos}-arm64"
  note "                the app will report that the engine's runtime could not be initialised"
  missing=1
fi

# ---------------------------------------------------------------- Sample and runtime agree?
# A terrain layer records the PROJ version and the proj.db it was prepared with, and
# the engine refuses to read it with any other ("PROJ version differs from the
# recorded version …"; no alternate transform is selected). A sample prepared on a
# Mac with one PROJ and a runtime staged from a prefix with another therefore
# shows no relief, which looks like an iOS failure and is not one. Say so here.
if [ -f "$OUT/Samples/Tetons.bcarto/project.json" ] && [ -f "$OUT/EngineRuntime/proj/proj.db" ]; then
  staged_version=$(python3 - "$runtime_prefix/share/carto-native/build-info.json" <<'PY' 2>/dev/null || true
import json, sys
with open(sys.argv[1]) as f:
    print(json.load(f)["sources"]["proj"]["version"])
PY
)
  pin=$(python3 - "$OUT/Samples/Tetons.bcarto/project.json" "$(sha "$OUT/EngineRuntime/proj/proj.db")" "$staged_version" <<'PY'
import json, sys
project, staged_sha, staged_version = sys.argv[1:4]
pins = set()
def walk(node):
    if isinstance(node, dict):
        if "proj_version" in node and "proj_db_sha256" in node:
            pins.add((node["proj_version"], node["proj_db_sha256"]))
        for value in node.values():
            walk(value)
    elif isinstance(node, list):
        for value in node:
            walk(value)
with open(project) as f:
    walk(json.load(f))
staged = "PROJ %s with proj.db %s" % (staged_version or "of unknown version", staged_sha[:12])
if not pins:
    print("ok no terrain layer records a PROJ version")
for version, digest in sorted(pins):
    same = digest == staged_sha and (not staged_version or version == staged_version)
    recorded = "PROJ %s with proj.db %s" % (version, digest[:12])
    if same:
        print("ok its relief records %s, as staged" % recorded)
    else:
        print("MISMATCH its relief records %s, but the staged runtime is %s" % (recorded, staged))
PY
)
  while IFS= read -r line; do
    case "$line" in
      ok\ *)
        note "Tetons.bcarto   PROJ pin: ${line#ok }"
        echo "Tetons.bcarto PROJ pin: ${line#ok }" >> "$SOURCES" ;;
      MISMATCH\ *)
        note "Tetons.bcarto   WARNING: ${line#MISMATCH }."
        note "                The engine will refuse the relief layer (vectors still draw). Stage a sample prepared"
        note "                with the runtime's PROJ: scripts/prepare-beta-sample.py where the host build links that"
        note "                PROJ, then pass its Tetons.bcarto with --tetons."
        echo "Tetons.bcarto PROJ pin MISMATCH: ${line#MISMATCH }" >> "$SOURCES"
        missing=1 ;;
    esac
  done <<< "$pin"
fi

# ---------------------------------------------------------------- Native link settings
# Two things per SDK, both written to NativeLink.xcconfig as CARTO_IOS_NATIVE_LDFLAGS
# (Config/EngineSpike.xcconfig appends it to OTHER_LDFLAGS):
#
# 1. Whether the engine archive already holds GDAL and the rest (merged: what
#    scripts/build-engine-ios.sh produces), or the app must link the prefix's static
#    archives. An archive path must not contain a space: an xcconfig value is split
#    on them.
# 2. The SDK libraries and frameworks rustc said the final link needs
#    (libcarto_ffi.native-static-libs.txt, written by scripts/build-engine-ios.sh).
#    The package manifest links the ones known when it was written; passing rustc's
#    own list as well keeps the link right when the engine starts to need another.
#    Naming a library twice is harmless. The ones the manifest lacks are reported,
#    so they can be added to app/Packages/CartoEngine/Package.swift.
link="$OUT/NativeLink.xcconfig"
{
  echo "// Generated by app/iOS/EngineSpike/scripts/stage-inputs.sh. Do not edit; run it again."
} > "$link"
PACKAGE="$ROOT/app/Packages/CartoEngine"
# What the manifest links on iOS, as "-lname" and "-framework Name" lines; empty
# when the manifest cannot be read (then nothing is reported as missing from it).
manifest_links=$( (cd "$PACKAGE" && swift package dump-package 2>/dev/null) | python3 -c '
import json, sys
try:
    manifest = json.load(sys.stdin)
except ValueError:
    sys.exit(0)
for target in manifest.get("targets", []):
    for setting in target.get("settings", []):
        if setting.get("tool") != "linker":
            continue
        condition = setting.get("condition") or {}
        platforms = condition.get("platformNames")
        if platforms and "ios" not in platforms:
            continue
        kind = setting.get("kind", {})
        if "linkedLibrary" in kind:
            print("-l" + kind["linkedLibrary"]["_0"])
        if "linkedFramework" in kind:
            print("-framework " + kind["linkedFramework"]["_0"])
' || true)
# "<sdk setting pattern> <prefix directory> <platform variant in the XCFramework> <Rust target>"
for row in "iphonesimulator* iphonesimulator-arm64 simulator aarch64-apple-ios-sim" \
           "iphoneos* iphoneos-arm64 device aarch64-apple-ios"; do
  set -- $row
  pattern="$1"; prefix="$PREFIX_ROOT/$2"; variant="$3"; target="$4"
  archive=""
  if [ -f "$XCFRAMEWORK/Info.plist" ]; then
    archive=$(python3 - "$XCFRAMEWORK" "$variant" <<'PY'
import plistlib, sys, os
root, variant = sys.argv[1], sys.argv[2]
with open(os.path.join(root, "Info.plist"), "rb") as f:
    info = plistlib.load(f)
for library in info.get("AvailableLibraries", []):
    if library.get("SupportedPlatform") != "ios":
        continue
    is_simulator = library.get("SupportedPlatformVariant") == "simulator"
    if is_simulator == (variant == "simulator"):
        print(os.path.join(root, library["LibraryIdentifier"], library["LibraryPath"]))
        break
PY
)
  fi
  if [ -z "$archive" ] || [ ! -f "$archive" ]; then
    echo "// $variant: no iOS $variant library in $XCFRAMEWORK yet; nothing decided." >> "$link"
    note "NativeLink      $variant: no engine library in the XCFramework yet (run scripts/build-engine-ios.sh, then this script again)"
    continue
  fi

  flags=""
  # Count, and ignore nm's own status: it exits 1 on the engine archive (members
  # without symbols, one it cannot read), and under pipefail `grep -q` would also
  # kill it with SIGPIPE at the first match. Either way a merged archive would
  # read as not merged.
  defined=$(xcrun nm -gU "$archive" 2>/dev/null \
    | awk '$2 == "T" && $3 == "_GDALAllRegister" { n++ } END { print n + 0 }' || true)
  if [ "${defined:-0}" -gt 0 ]; then
    echo "// $variant: merged. $archive defines GDALAllRegister; no prefix archive is linked." >> "$link"
    note "NativeLink      $variant: merged (the engine archive holds the native libraries)"
  elif [ -f "$prefix/lib/libgdal.a" ]; then
    case "$prefix" in *" "*) echo "stage-inputs.sh: the prefix path contains a space: $prefix" >&2; exit 1 ;; esac
    flags=$(find "$prefix/lib" -maxdepth 1 -name 'lib*.a' | sort | tr '\n' ' ')
    echo "// $variant: prefix. $archive does not define GDALAllRegister; the archives of $prefix/lib are linked." >> "$link"
    note "NativeLink      $variant: prefix ($(echo "$flags" | wc -w | tr -d ' ') archives from $prefix/lib)"
  else
    echo "// $variant: UNRESOLVED. $archive does not define GDALAllRegister and $prefix/lib/libgdal.a is absent." >> "$link"
    note "NativeLink      $variant: UNRESOLVED: the engine archive lacks GDAL and $prefix/lib/libgdal.a is absent; the link will fail"
    missing=1
  fi

  # rustc's list belongs to one build of the archive: take the profile whose archive
  # is the one in the XCFramework.
  natives=""
  for profile in release debug; do
    built="$ROOT/engine/target/$target/$profile"
    if [ -f "$built/libcarto_ffi.native-static-libs.txt" ] && cmp -s "$built/libcarto_ffi.a" "$archive"; then
      natives="$built/libcarto_ffi.native-static-libs.txt"
      break
    fi
  done
  if [ -n "$natives" ]; then
    # One "-lname" or "-framework Name" per line, each once, in rustc's order.
    listed=$(tr -s ' \t' '\n\n' < "$natives" | awk '
      $0 == "-framework" { framework = 1; next }
      framework { line = "-framework " $0; framework = 0 }
      !framework && line == "" { line = $0 }
      line != "" { if (!seen[line]++) print line; line = "" }')
    uncovered=""
    if [ -n "$manifest_links" ]; then
      # libSystem, libc and libm are linked into every program.
      uncovered=$(printf '%s\n' "$listed" | grep -vxF -e "$manifest_links" -e -lSystem -e -lc -e -lm | tr '\n' ' ' || true)
    fi
    flags="$flags$(printf '%s\n' "$listed" | tr '\n' ' ')"
    echo "// $variant: SDK libraries from $natives" >> "$link"
    if [ -n "${uncovered// /}" ]; then
      echo "// $variant: not in app/Packages/CartoEngine/Package.swift: $uncovered" >> "$link"
      note "NativeLink      $variant: rustc names SDK libraries the package manifest does not link: $uncovered"
      note "                they are linked through NativeLink.xcconfig; add them to app/Packages/CartoEngine/Package.swift"
    else
      note "NativeLink      $variant: the package manifest covers every SDK library rustc names"
    fi
  else
    echo "// $variant: no libcarto_ffi.native-static-libs.txt for this archive under engine/target/$target; the package manifest's list is relied on." >> "$link"
    note "NativeLink      $variant: no native-static-libs list for this archive; relying on the package manifest"
  fi
  flags="$flags${CARTO_IOS_EXTRA_LDFLAGS:-}"
  if [ -n "${flags// /}" ]; then
    echo "CARTO_IOS_NATIVE_LDFLAGS[sdk=$pattern] = $flags" >> "$link"
  fi
done

note "inputs in $OUT; provenance in $SOURCES"
if ! ls "$OUT"/Samples/*.bcarto/manifest.json > /dev/null 2>&1; then
  echo "stage-inputs.sh: no sample package was staged; the app would have nothing to open" >&2
  exit 1
fi
if [ "$STRICT" = 1 ] && [ "$missing" = 1 ]; then
  echo "stage-inputs.sh: --strict: something above is missing" >&2
  exit 1
fi
