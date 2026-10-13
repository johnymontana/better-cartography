# M2 Terrain v1 internal Mac preview

This preview packages the accepted M2 Terrain v1 workflow for people with read access
to the private `johnymontana/better-cartography` repository. It uses the owner's approved
internal-preview signing policy: ad-hoc signing, without a Developer ID identity or
Apple notarization. Production signing remains separate under
[ADR 0008](https://github.com/johnymontana/better-cartography/blob/v0.2.0-m2/docs/adr/0008-direct-distribution-first.md).

| Item | Preview |
|---|---|
| Release tag | `v0.2.0-m2` (prerelease) |
| App version / build | `0.2.0` / `2` |
| Supported Mac | Apple silicon, macOS 27 or later; no Intel build |
| Application asset | `Better-Cartography-0.2.0-m2-macos-arm64.zip` |
| Additional assets | `SHA256SUMS`, `release-manifest.json` |
| Package validation | Executed results and provenance are recorded in [#492](https://github.com/johnymontana/better-cartography/issues/492) and the release page |

The app package includes its native libraries, GDAL data, PROJ database and datum grids,
DuckDB spatial extension and compiled terrain shaders. Running it requires neither Xcode
nor Homebrew. The supported OS and processor requirements still apply on another Mac.

## Download with a browser

Sign in to GitHub with an account that can read this repository. Open
[the M2 preview release](https://github.com/johnymontana/better-cartography/releases/tag/v0.2.0-m2)
and download the application ZIP and `SHA256SUMS` from **Assets** into the same folder.
The optional `release-manifest.json` records build provenance and the archive's hash.
GitHub's **Source code** archives contain source, not the Mac application. Sharing the
release link does not grant access to the private repository.

## Download with GitHub CLI or a token

Authenticate interactively, then download the explicitly named prerelease:

```sh
gh auth login --hostname github.com --web
gh release download v0.2.0-m2 \
  --repo johnymontana/better-cartography \
  --pattern 'Better-Cartography-0.2.0-m2-macos-arm64.zip' \
  --pattern SHA256SUMS \
  --pattern release-manifest.json \
  --dir ./m2-preview
```

Use this tag rather than a latest-release shortcut. See the official
[login](https://cli.github.com/manual/gh_auth_login) and
[download](https://cli.github.com/manual/gh_release_download) command references.

For token access, supply `GH_TOKEN` through your secret manager or enter it at a hidden
prompt. This example uses macOS's default **zsh** and leaves the token only in the
subshell's environment:

```zsh
(
  set +x
  read -rs 'GH_TOKEN?GitHub token: '
  print
  export GH_TOKEN
  gh release download v0.2.0-m2 \
    --repo johnymontana/better-cartography \
    --pattern 'Better-Cartography-0.2.0-m2-macos-arm64.zip' \
    --pattern SHA256SUMS \
    --pattern release-manifest.json \
    --dir ./m2-preview
)
```

The account needs repository access. Where supported, restrict a fine-grained token to
this repository with **Contents: read**. Outside/repository collaborator limitations may
require GitHub CLI's web login or a classic token with the broader `repo` scope. Follow
any organization approval or SSO requirements. Keep tokens out of URLs, source files,
command-line arguments and shell history.
[GitHub's token permissions and limitations](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens).

REST clients can resolve the release by tag and request the selected asset's API URL
using bearer authentication and `Accept: application/octet-stream`. Handle either the
binary response or its redirect. The private browser download URL is not a public,
token-free endpoint.
[Release asset API and Contents permission](https://docs.github.com/en/rest/releases/assets#get-a-release-asset).

## Verify and install

In the folder containing the downloads, run:

```sh
shasum -a 256 -c SHA256SUMS
```

The application ZIP must report `OK`. If it differs, download both files again. This
checks the archive against the release checksum; it does not provide an Apple identity
signature or notarization.

1. Quit any running Better Cartography preview. Double-click the ZIP in Finder.
2. Move **Better Cartography.app** into **Applications**, then open it once.
3. If macOS blocks this unnotarized preview, open **System Settings → Privacy & Security**.
   In Security, choose **Open** or **Open Anyway** for Better Cartography, confirm, and
   authenticate when prompted. The option is available for about an hour after the
   attempted launch. [Apple's per-app approval instructions](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).

Use the per-app approval rather than disabling Gatekeeper or recursively removing
quarantine. If the checksum differs or macOS reports that the app is damaged, report
the exact message. Managed Macs may need administrator approval.

## Terrain v1 scope and moving maps

M2 adds local elevation import and inspection, CPU/Metal terrain execution, classic and
multidirectional shading, ground-unit generalization and map-scale shade blending,
local illumination and horizon ambient occlusion, tone curves, masks and lake
flattening, hypsometric tint, contours and slope/aspect class polygons. Native graph
editing, presets, comparison, Undo/Redo, Save/reopen and georeferenced raster/SVG export
are included. The accepted M1 styling, labels, tables and map exports remain available.
The complete evidence is linked from
[M2's accepted exit issue](https://github.com/johnymontana/better-cartography/issues/40)
and the [qualification report](https://github.com/johnymontana/better-cartography/blob/v0.2.0-m2/docs/qa/terrain-qualification-evidence/run02/RESULTS.md).

For maps that travel between Macs, choose a **managed copy** when importing terrain and
copy the entire `.bcarto` package. Managed DEM files travel inside that package. A linked
local DEM must remain available at its recorded path with the same bytes; compatible
replacement and relinking are future work. Terrain also verifies its recorded local
projection database/grid identities. The bundled PROJ resources support the preview's
recorded environment; a map created against different resources may require those exact
resources or a new terrain import. Missing or changed inputs produce an error rather
than a silent substitution or download.

## Known limits

- Terrain v2 retouch, compatible replacement/relinking, remote terrain preparation and
  the full two-cartographer Eduard comparison remain in
  [M3.5](https://github.com/johnymontana/better-cartography/milestone/12). Optional neural
  relief is deferred separately. These are not shipped M2 capabilities.
- M2's final measured full-size warm-preview p95 was **2.03–2.32 seconds** on an
  M3 Max with 64 GiB RAM, within the owner's accepted **under-three-second** limit.
  This is qualified workflow evidence, not a timing guarantee for this download on
  another Mac. A 16-GB Mac and the larger Terrain v2 workloads remain unqualified.
- Supported local/managed inputs can work offline with their recorded resources.
  Remote raster/vector layers still require their services and network access.
- The bundled raster reader supports GeoTIFF/COG, VRT, PNG, JPEG, WebP, WMS/XYZ and raw
  rasters. JPEG2000, NetCDF, HDF, ERDAS Imagine and ASCII grid are unsupported by this
  preview even if offered by the generic import panel; convert them to GeoTIFF first.
- Historical Save hang [#293](https://github.com/johnymontana/better-cartography/issues/293)
  and broader canvas performance [#286](https://github.com/johnymontana/better-cartography/issues/286)
  remain tracked in M6. Their earlier bounded checks do not claim those issues fixed.
- This preview has no automatic updater. Download subsequent previews explicitly.
  Production distribution/signing remain tracked separately in
  [#71](https://github.com/johnymontana/better-cartography/issues/71),
  [#72](https://github.com/johnymontana/better-cartography/issues/72) and
  [#73](https://github.com/johnymontana/better-cartography/issues/73).

## Build, package and release validation

From a clean committed checkout on Apple silicon with Xcode 27, Python 3.11+ and the
repository's build prerequisites:

```sh
scripts/build-preview.sh
python3 scripts/package-preview.py --version 0.2.0-m2 --output dist/0.2.0-m2
```

The packager stages a copy, embeds this guide, bundles the pinned native runtime and
dependency notices, signs ad hoc, audits load paths, and checks the extracted ZIP's code
signature. `app/build/PreviewBuild.json` binds the build to its source, executable,
Cargo lockfile, Swift package pins and toolchain. The app contains `ReleaseMetadata.json`
and `licenses/dependency-notices.json`; the downloadable manifest records the archive
hash. Use a fresh output directory for each attempt. `--readme` selects a different
guide explicitly; the known M1/M2 versions select their matching guide by default.

Use `--source-commit <full-commit>` only for an equivalent integrated commit. The
packager checks source equivalence and refuses a dirty checkout, mismatched app
version/architecture/minimum OS, changed executable, missing notices or existing outputs.

M2 feature acceptance does not substitute for release packaging tests. Publication requires local
CI on the current merge, ZIP extraction/signature/dependency checks, and an isolated
native test of the actual packaged app with developer dependencies and network denied.
That check covers managed terrain import, Final rendering/export, Save/reopen and moved
app/map paths. The final release and
[#492](https://github.com/johnymontana/better-cartography/issues/492) record executed
results, provenance and their limits. This guide describes the required checks; it does
not establish their outcomes. A simulated clean environment on this Mac does not establish
an actual test on a second physical Mac.
