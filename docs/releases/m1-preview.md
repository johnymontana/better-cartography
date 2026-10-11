# M1 internal Mac preview

This is an internal preview for people with read access to the private
`johnymontana/better-cartography` repository. It is ad-hoc signed, with no Developer ID
signature or Apple notarization. The owner approved this internal exception to the
production distribution policy in [ADR 0008](../adr/0008-direct-distribution-first.md).
It is not the production notarized release described there.

| Item | Preview |
|---|---|
| Release tag | `v0.1.0-m1` (prerelease) |
| App version / build | `0.1.0` / `1` |
| Supported Mac | Apple silicon, macOS 27 or later; no Intel build |
| Application asset | `Better-Cartography-0.1.0-m1-macos-arm64.zip` |
| Checksum asset | `SHA256SUMS` |
| Runtime validation | Extracted app passed isolated first launch and rendering; local import, projection, Save and reopen passed |

## Download with a browser

Sign in to GitHub with an account that can read this repository, then open
[the M1 preview release](https://github.com/johnymontana/better-cartography/releases/tag/v0.1.0-m1)
and under **Assets**, download the application ZIP and `SHA256SUMS`
to the same folder. GitHub's automatically generated **Source code** archives contain
source, not the Mac application. A private release does not grant repository access to
someone who receives its link.

## Download with GitHub CLI or a token

For interactive use, authenticate with [GitHub CLI](https://cli.github.com/manual/gh_auth_login):

```sh
gh auth login --hostname github.com --web
gh release download v0.1.0-m1 \
  --repo johnymontana/better-cartography \
  --pattern 'Better-Cartography-0.1.0-m1-macos-arm64.zip' \
  --pattern SHA256SUMS \
  --dir ./m1-preview
```

Use the explicit tag: this is a prerelease, so a latest-release shortcut is not the
intended download. `gh release download` handles authentication and asset redirects.
[Download command reference](https://cli.github.com/manual/gh_release_download).

For token-based access, provide `GH_TOKEN` through your secret manager or a hidden prompt,
then run the same download command. For example, in macOS's default **zsh**:

```zsh
(
  set +x
  read -rs 'GH_TOKEN?GitHub token: '
  print
  export GH_TOKEN
  gh release download v0.1.0-m1 \
    --repo johnymontana/better-cartography \
    --pattern 'Better-Cartography-0.1.0-m1-macos-arm64.zip' \
    --pattern SHA256SUMS \
    --dir ./m1-preview
)
```

The token disappears from the shell when the subshell exits; `set +x` prevents shell
tracing from printing it. The account must already have repository access. Where supported for that account,
use a fine-grained token restricted to this repository with **Contents: read** (Metadata
read is automatic). Outside/repository collaborator restrictions can require GitHub CLI's
web login or a classic token with the broader `repo` scope. Follow the account or
organization's approval/SSO policy. Keep tokens out of URLs, command-line arguments,
source files and shell history.
[GitHub token scope and limitations](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens).

REST clients can look up the release by tag, then download the chosen asset's API URL
with `Accept: application/octet-stream` and bearer authentication. Handle either a binary
response or a redirect; do not treat the browser URL as a public token-free endpoint.
[Release asset API and Contents permission](https://docs.github.com/en/rest/releases/assets#get-a-release-asset).

## Verify and install

In the folder containing both downloads, run:

```sh
shasum -a 256 -c SHA256SUMS
```

The application ZIP must report `OK`. If it does not, download both files again before
installing. The checksum checks the downloaded bytes against the release manifest; it is
not an Apple identity signature or notarization.

1. Double-click the ZIP in Finder to extract **Better Cartography.app**.
2. Move the app into **Applications**, then open it once.
3. If macOS blocks it as an unidentified or unverified developer, open **System Settings →
   Privacy & Security**, find the blocked app in Security, and choose **Open Anyway**
   (macOS may first show **Open**). Confirm the app name and authenticate when prompted.
   The option appears after the attempted launch and is available for about an hour.
   [Apple's manual app-approval instructions](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).

This deliberately uses macOS's per-app approval UI. Do not disable Gatekeeper globally
or remove quarantine recursively. If the checksum differs or macOS reports a damaged app,
report the exact message rather than applying a bypass. A managed Mac may require its
administrator to allow this preview.

## Preview scope and known limitations

The accepted M1 feature set and evidence are in the [M1 handoff](../m1-status.md).
Packaging is tracked separately in [#307](https://github.com/johnymontana/better-cartography/issues/307).

- The historical Save activity-semaphore hang remains open in M6
  [#293](https://github.com/johnymontana/better-cartography/issues/293). The reproducible
  pending-inspector-edit Save bug was fixed; that does not resolve the historical hang.
- Performance follow-up [#286](https://github.com/johnymontana/better-cartography/issues/286)
  remains open. The M3 Max trackpad review passed, but sustained 60 fps and M2 Air
  performance are not established. Remote raster/vector sources still depend on network
  latency; offline startup does not make remote layers available offline.
- The bundled raster reader supports GeoTIFF/COG, VRT, PNG, JPEG, WebP, WMS/XYZ and raw
  rasters. JPEG2000, NetCDF, HDF, ERDAS Imagine and ASCII grid are not supported by this
  preview, even where the generic import panel offers those extensions. Convert these
  sources to GeoTIFF before import. The bundled PROJ resources include the full datum grids.
- This preview has no automatic updater. Download a subsequent preview explicitly.
  Production dependency packaging, release automation and Developer ID/notarization remain
  tracked in [#71](https://github.com/johnymontana/better-cartography/issues/71),
  [#72](https://github.com/johnymontana/better-cartography/issues/72) and
  [#73](https://github.com/johnymontana/better-cartography/issues/73).

## Build and package locally

From a clean committed checkout on Apple silicon with Xcode 27, Python 3.11+ and the repository's build
prerequisites installed:

```sh
scripts/build-preview.sh
python3 scripts/package-preview.py --version 0.1.0-m1 --output dist/0.1.0-m1
```

The build script prepares the bounded native prefix at `deps/downloads/preview/install`,
collects dependency notices, builds the optimized engine and app, and writes
`app/build/PreviewBuild.json`. That record identifies the build source, executable hash,
Cargo lockfile hash, Swift package pins and toolchain versions. Notice collection can be
prepared separately with:

```sh
python3 scripts/collect-preview-licenses.py --fetch \
  --output deps/downloads/preview/licenses
```

Packaging works on a staged copy. It checks the recorded source and executable, bundles
native libraries, full PROJ datum grids and the pinned DuckDB spatial extension, collects
notices from the local cache without fetching, and signs the app ad hoc. The original build
product remains unchanged. Its outputs are the application ZIP, `SHA256SUMS` and
`release-manifest.json`; the app contains `ReleaseMetadata.json` with provenance and
`licenses/dependency-notices.json` with notice versions, origins and file hashes.

Use `--source-commit <full-commit>` only to identify an equivalent integrated main commit:
the packager requires equivalent source and verifies app/engine/vendor build inputs.
It refuses a dirty checkout, unexpected app version/architecture/minimum OS, changed
executable, missing material notices or existing output files. Use a new output directory
for another packaging attempt. Final source and archive hashes belong in generated metadata
and release assets, never in this guide, which is itself copied into the app.

## Release validation record

The packaged app passed first launch and local-runtime checks from `/tmp` with sandbox
rules denying network access, Homebrew, the source checkout and `~/.duckdb`. Native checks
imported a GeoPackage and GeoTIFF, changed to Equal Earth, rendered the raster, then saved
and reopened both layers with the CRS preserved. This establishes that those local flows
use the bundled runtime; it does not establish offline availability for remote layers.

The ZIP was checksum-checked and re-extracted. Its code signature and complete Mach-O
dependency audit passed; its resources passed offline GeoPackage/GeoTIFF import and PNG
render probes, and the extracted native app reopened and rendered the saved map offline.
The dependency inventory includes 317 components and 722 notice/provenance files.

Publication is gated on the complete current-main local CI run. The release page records
that result; its generated manifest identifies the final source commit, asset hash and
signing status. Locally run checks replace hosted Actions while its budget is exhausted.
