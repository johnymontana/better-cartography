#!/usr/bin/env bash
# The minimum macOS (ADR 0006) is written in five places that must agree (#175): the app,
# the engine, the engine's and the agent's Swift packages and the static vcpkg dependencies. Print each and
# fail when one is missing or they differ. CI's Engine job and `make test` run it.
#
# The engine's Swift package may also name a minimum iOS (`.iOS("…")` after `.macOS("…")`)
# for the iOS engine spike. That entry does not change the macOS rule above. The minimum iOS
# is reported separately, from every place that writes one, and those places must agree.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# file|sed expression printing the version from the line that holds it
CHECKS=(
  'app/project.yml|s/^[[:space:]]*MACOSX_DEPLOYMENT_TARGET:[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'engine/.cargo/config.toml|s/^[[:space:]]*MACOSX_DEPLOYMENT_TARGET[[:space:]]*=[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'app/Packages/CartoEngine/Package.swift|s/.*platforms:[[:space:]]*\[\.macOS("\([0-9.]*\)")\(,[[:space:]]*\.iOS("[0-9.]*")\)\{0,1\}\].*/\1/p'
  'app/Packages/CartoAgent/Package.swift|s/.*platforms:[[:space:]]*\[\.macOS("\([0-9.]*\)")\].*/\1/p'
  'deps/triplets/arm64-osx-release.cmake|s/^[[:space:]]*set(VCPKG_OSX_DEPLOYMENT_TARGET[[:space:]]*"\([0-9.]*\)").*/\1/p'
)

# The minimum iOS, in the same form. Every place is optional: a file that is absent or
# names no iOS target is skipped, so a checkout without the iOS build passes unchanged.
IOS_CHECKS=(
  'app/Packages/CartoEngine/Package.swift|s/.*platforms:[[:space:]]*\[\.macOS("[0-9.]*"),[[:space:]]*\.iOS("\([0-9.]*\)")\].*/\1/p'
  'app/project-ios-spike.yml|s/^[[:space:]]*IPHONEOS_DEPLOYMENT_TARGET:[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'app/iOS/EngineSpike/project-host-only.yml|s/^[[:space:]]*IPHONEOS_DEPLOYMENT_TARGET:[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'engine/.cargo/config.toml|s/^[[:space:]]*IPHONEOS_DEPLOYMENT_TARGET[[:space:]]*=[[:space:]]*"\([0-9.]*\)".*/\1/p'
  'deps/ios/build-native.sh|s/^IOS_MIN=\${IOS_DEPLOYMENT_TARGET:-\([0-9.]*\)}.*/\1/p'
)

status=0
first=""
for check in "${CHECKS[@]}"; do
  file="${check%%|*}"
  expr="${check#*|}"
  found="$(sed -n "$expr" "$ROOT/$file")"
  if [[ -z "$found" || "$found" == *$'\n'* ]]; then
    echo "error: $file: expected exactly one deployment target, found '${found//$'\n'/, }'" >&2
    status=1
    continue
  fi
  printf '%-42s %s\n' "$file" "$found"
  if [[ -z "$first" ]]; then
    first="$found"
  elif [[ "$found" != "$first" ]]; then
    status=1
  fi
done

if [[ $status -ne 0 ]]; then
  echo "error: the macOS deployment targets above must all be equal (AGENTS.md, Known constraints)" >&2
fi

ios_status=0
ios_first=""
for check in "${IOS_CHECKS[@]}"; do
  file="${check%%|*}"
  expr="${check#*|}"
  [[ -f "$ROOT/$file" ]] || continue
  found="$(sed -n "$expr" "$ROOT/$file")"
  [[ -n "$found" ]] || continue
  if [[ "$found" == *$'\n'* ]]; then
    echo "error: $file: expected at most one iOS deployment target, found '${found//$'\n'/, }'" >&2
    ios_status=1
    continue
  fi
  printf '%-42s %s (iOS)\n' "$file" "$found"
  if [[ -z "$ios_first" ]]; then
    ios_first="$found"
  elif [[ "$found" != "$ios_first" ]]; then
    ios_status=1
  fi
done

if [[ $ios_status -ne 0 ]]; then
  echo "error: the iOS deployment targets above must all be equal" >&2
  status=1
fi
exit $status
