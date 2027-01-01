#!/usr/bin/env bash
# The agent runs local models only (ADR 0004, amendment of 2026-10-13; #41): no Private
# Cloud Compute, no Anthropic or other cloud package, and no download in the inference
# path. Fail when any of these appear:
#   - in the agent package's inference directories (Providers, Conversation, Store,
#     Catalog, Probe, Testing, Tools, Coordination, Host, Headless, Runner, Skills) or anywhere in the app's own sources: Private Cloud Compute under
#     any spelling (PrivateCloudCompute…, privateCloudCompute…), Anthropic/anthropic,
#     the Hugging Face download APIs (HubClient, HubDownloader, HubApi, downloadSnapshot,
#     snapshot(from:, from(pretrained:, #hubDownloader), networking (URLSession,
#     URLRequest, NWConnection), or `import HuggingFace|Hub|Network|MLXHuggingFace`;
#   - Private Cloud Compute or Anthropic (any spelling above) in Install/: the release
#     installer may download weights, never name a cloud model;
#   - `ModelFetch` (the explicit test-prep download) outside Install/ and Probe/;
#   - Install/ModelFetch.swift not wrapped in `#if DEBUG` (the probe's preparation is not
#     in a release build; the rest of Install/ is the consent-gated release installer, #42);
#   - the installer types (ModelInstaller, ModelManagement, OfflineBundleImporter,
#     HubTransport) named in inference directories, including Skills/: only
#     Install/, Probe/ and the app's own sources may drive an installation;
#   - a package URL containing "anthropic", or an MLXHuggingFace product (its macros
#     download), in the agent's Package.swift or app/project.yml (comments excepted).
# Install/ is the only agent directory allowed to import HuggingFace and download (#42).
# Both iOS hosts are local-only. Only CartoTransport may use networking, and the
# Reader and its shared libraries also exclude embedded browsers (PL-40, RD-02).
# CI's Engine job ("Agent local-only guard") and `make test` run it.
#
#   scripts/check-agent-local-only.sh [ROOT]   # ROOT defaults to the repository
set -euo pipefail
ROOT="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
AGENT="app/Packages/CartoAgent"

INFERENCE='PrivateCloudCompute|privateCloudCompute|[Aa]nthropic|HubClient|HubDownloader|HubApi|downloadSnapshot|snapshot\(from|from\(pretrained|#hubDownloader|import[[:space:]]+(HuggingFace|Hub|MLXHuggingFace)([[:space:];.]|$)'
PATTERN="$INFERENCE"'|URLSession|URLRequest|NWConnection|import[[:space:]]+Network([[:space:];.]|$)'
READER='WKWebView|WebKit|CFNetwork|NSURLConnection|import[[:space:]]+CartoTransport'
SCANNED=(
  "$AGENT/Sources/CartoAgent/Providers"
  "$AGENT/Sources/CartoAgent/Conversation"
  "$AGENT/Sources/CartoAgent/Store"
  "$AGENT/Sources/CartoAgent/Catalog"
  "$AGENT/Sources/CartoAgent/Probe"
  "$AGENT/Sources/CartoAgent/Testing"
  "$AGENT/Sources/CartoAgent/Tools"
  "$AGENT/Sources/CartoAgent/Coordination"
  "app/Packages/CartoResources/Sources"
  "$AGENT/Sources/CartoAgent/Host"
  "$AGENT/Sources/CartoAgent/Headless"
  "app/Headless"
  "$AGENT/Sources/CartoAgent/Runner"
  "$AGENT/Sources/CartoAgent/Skills"
  "app/Sources"
  "app/iOS/Reader"
  "app/iOS/Authoring"
  "app/iOS/Packages/FieldKit"
  "app/iOS/Packages/CartoTransport"
  "app/Packages/PublishedMapKit"
  "app/Packages/CartoResources/Sources"
)

status=0
found_any=0
for dir in "${SCANNED[@]}"; do
  [[ -d "$ROOT/$dir" ]] || continue
  found_any=1
  case "$dir" in
    app/iOS/Reader|app/iOS/Packages/FieldKit|app/Packages/PublishedMapKit) pattern="$PATTERN|$READER" ;;
    app/iOS/Packages/CartoTransport) pattern="$INFERENCE" ;;
    *) pattern="$PATTERN" ;;
  esac
  if hits="$(grep -rnE --include='*.swift' "$pattern" "$ROOT/$dir")"; then
    echo "error: cloud, network or download reference in $dir:" >&2
    echo "${hits//$ROOT\//}" >&2
    status=1
  fi
done
# Install/ ships in release (#42) and may download, but never names a cloud model.
INSTALL="$AGENT/Sources/CartoAgent/Install"
if [[ -d "$ROOT/$INSTALL" ]]; then
  if hits="$(grep -rnE --include='*.swift' 'PrivateCloudCompute|privateCloudCompute|[Aa]nthropic' "$ROOT/$INSTALL")"; then
    echo "error: cloud-model reference in the release installer ($INSTALL):" >&2
    echo "${hits//$ROOT\//}" >&2
    status=1
  fi
fi
# The test-prep download is reachable from the probe alone.
for dir in "${SCANNED[@]}"; do
  [[ -d "$ROOT/$dir" && "$dir" != "$AGENT/Sources/CartoAgent/Probe" ]] || continue
  if hits="$(grep -rnE --include='*.swift' 'ModelFetch' "$ROOT/$dir")"; then
    echo "error: ModelFetch (the explicit test-prep download) used outside Install/ and Probe/ ($dir):" >&2
    echo "${hits//$ROOT\//}" >&2
    status=1
  fi
done

# Every iOS source root and package must have an explicit policy above. The
# generated Xcode project and local build products are never source roots.
for base in app/iOS app/iOS/Packages; do
  [[ -d "$ROOT/$base" ]] || continue
  while IFS= read -r entry; do
    path="${entry#$ROOT/}"
    case "$path" in
      app/iOS/Reader|app/iOS/Authoring|app/iOS/Packages|app/iOS/Packages/FieldKit|app/iOS/Packages/CartoTransport) ;;
      app/iOS/BetterCartographyMobile.xcodeproj|app/iOS/build) ;;
      *) echo "error: $path is not covered by the iOS local-only guard" >&2; status=1 ;;
    esac
  done < <(find "$ROOT/$base" -mindepth 1 -maxdepth 1 \( -type d -o -type l -o -name '*.swift' \))
done

spec=app/iOS/project.yml
if [[ -f "$ROOT/$spec" ]] && hits="$(grep -nE "$PATTERN|$READER|MLXHuggingFace|ModelFetch|Network\.framework" "$ROOT/$spec" | grep -vE '^[0-9]+:[[:space:]]*#')"; then
  echo "error: $spec references a network or cloud model dependency:" >&2
  echo "$hits" >&2
  status=1
fi

# The probe's preparation compiles into debug builds only.
fetch="$ROOT/$AGENT/Sources/CartoAgent/Install/ModelFetch.swift"
if [[ -f "$fetch" ]] && ! grep -qE '^#if DEBUG([[:space:]]|$)' "$fetch"; then
  echo "error: ${fetch#$ROOT/} is not wrapped in #if DEBUG; the probe's model preparation must not ship in a release build" >&2
  status=1
fi

# Installing is reachable from Install/, the probe and the app only; the inference path
# reads the store and never names the installer.
for dir in Providers Conversation Store Catalog Testing Coordination Host Headless Runner Skills; do
  [[ -d "$ROOT/$AGENT/Sources/CartoAgent/$dir" ]] || continue
  if hits="$(grep -rnE --include='*.swift' 'ModelInstaller|ModelManagement|OfflineBundleImporter|HubTransport' "$ROOT/$AGENT/Sources/CartoAgent/$dir")"; then
    echo "error: installer type named outside Install/, Probe/ and app/Sources ($AGENT/Sources/CartoAgent/$dir):" >&2
    echo "${hits//$ROOT\//}" >&2
    status=1
  fi
done

if [[ $found_any -eq 0 ]]; then
  echo "error: none of the scanned directories exist under $ROOT" >&2
  exit 1
fi

# Any other agent source directory than Install/ and the scanned ones is unreviewed.
if [[ -d "$ROOT/$AGENT/Sources/CartoAgent" ]]; then
  while IFS= read -r dir; do
    name="$(basename "$dir")"
    case "$name" in
      Install|Providers|Conversation|Store|Catalog|Probe|Testing|Tools|Coordination|Host|Headless|Runner|Skills) ;;
      *)
        echo "error: $AGENT/Sources/CartoAgent/$name is not covered by this guard; add it to SCANNED (or justify it like Install/)" >&2
        status=1 ;;
    esac
  done < <(find "$ROOT/$AGENT/Sources/CartoAgent" -mindepth 1 -maxdepth 1 -type d)
  if loose="$(find "$ROOT/$AGENT/Sources/CartoAgent" -mindepth 1 -maxdepth 1 -name '*.swift')" && [[ -n "$loose" ]]; then
    echo "error: Swift files at the top of $AGENT/Sources/CartoAgent are not covered by this guard:" >&2
    echo "${loose//$ROOT\//}" >&2
    status=1
  fi
fi

# Native admission runs on hosts with no model code (PL-23).
resources="app/Packages/CartoResources"
if [[ -d "$ROOT/$resources/Sources" ]]; then
  if hits="$(grep -rnE --include='*.swift' 'import[[:space:]]+(CartoAgent|MLX[a-zA-Z]*|FoundationModels)([[:space:];]|$)' "$ROOT/$resources/Sources")"; then
    echo "error: model code in CartoResources: ${hits//$ROOT\//}" >&2
    status=1
  fi
fi

for manifest in "$AGENT/Package.swift" "$resources/Package.swift" "app/project.yml"; do
  [[ -f "$ROOT/$manifest" ]] || continue
  if hits="$(grep -nEi 'https?://[^"[:space:]]*anthropic' "$ROOT/$manifest")"; then
    echo "error: $manifest references a cloud-model package:" >&2
    echo "$hits" >&2
    status=1
  fi
  # Comment lines (Swift // or YAML #) may name it to explain why it is absent.
  if hits="$(grep -nE 'MLXHuggingFace' "$ROOT/$manifest" | grep -vE '^[0-9]+:[[:space:]]*(//|#)')"; then
    echo "error: $manifest uses the MLXHuggingFace product, whose macros download:" >&2
    echo "$hits" >&2
    status=1
  fi
done

if [[ $status -eq 0 ]]; then
  echo "agent local-only guard: ok"
fi
exit $status
