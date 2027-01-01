#!/usr/bin/env bash
# ADR 0006 and ADR 0019 require one deployment floor across macOS and iOS.
# A missing or ambiguous setting is as much an error as a different version.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# file|sed expression printing the version|optional label
# Accept the Mac-only Swift manifests and a matching iOS floor in the same list.
swift_platforms='s/^[[:space:]]*platforms:[[:space:]]*\[\.macOS("\([0-9.]*\)")\(,[[:space:]]*\.iOS("\1")\)\{0,1\}\].*/\1/p'
CHECKS=(
  'app/project.yml|s/^[[:space:]]*MACOSX_DEPLOYMENT_TARGET:[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'deps/native/manifest.json|s/^[[:space:]]*"deployment_target":[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'engine/.cargo/config.toml|s/^[[:space:]]*MACOSX_DEPLOYMENT_TARGET[[:space:]]*=[[:space:]]*"\([0-9.]*\)".*/\1/p|macOS'
  'engine/.cargo/config.toml|s/^[[:space:]]*IPHONEOS_DEPLOYMENT_TARGET[[:space:]]*=[[:space:]]*"\([0-9.]*\)".*/\1/p|iOS'
  "app/Packages/CartoEngine/Package.swift|$swift_platforms"
  "app/Packages/CartoAgent/Package.swift|$swift_platforms"
  'app/Packages/CartoResources/Package.swift|s/^[[:space:]]*platforms:[[:space:]]*\[\.macOS("\([0-9.]*\)"),[[:space:]]*\.iOS("\1")\].*/\1/p'
  'deps/triplets/arm64-osx-release.cmake|s/^[[:space:]]*set(VCPKG_OSX_DEPLOYMENT_TARGET[[:space:]]*"\([0-9.]*\)").*/\1/p'
  'app/iOS/project.yml|s/^[[:space:]]*iOS:[[:space:]]*"\([0-9.]*\)".*/\1/p'
)

status=0
first=""
for check in "${CHECKS[@]}"; do
  IFS='|' read -r file expr label <<< "$check"
  description="$file${label:+ ($label)}"
  found="$(sed -n "$expr" "$ROOT/$file")"
  if [[ -z "$found" || "$found" == *$'\n'* ]]; then
    echo "error: $description: expected exactly one deployment target, found '${found//$'\n'/, }'" >&2
    status=1
    continue
  fi
  printf '%-42s %s\n' "$description" "$found"
  if [[ -z "$first" ]]; then
    first="$found"
  elif [[ "$found" != "$first" ]]; then
    status=1
  fi
done

# Both apps must inherit the spec's one iOS deployment target.
if [[ $(grep -Ec '^[[:space:]]*(deploymentTarget|IPHONEOS_DEPLOYMENT_TARGET):' "$ROOT/app/iOS/project.yml") != 1 ]]; then
  echo "error: app/iOS/project.yml: use a single deploymentTarget without per-target overrides" >&2
  status=1
fi

if [[ $status -ne 0 ]]; then
  echo "error: the macOS and iOS deployment targets above must all be equal (AGENTS.md, Known constraints)" >&2
fi
exit $status
