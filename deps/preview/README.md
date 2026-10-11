# Native libraries for the internal M1 preview

This is the small dynamic packaging path for #307. It does not implement the
production static-dependency work in #72 or Developer ID notarization.

Run `deps/build-preview-native.sh` from the repository. It verifies the GDAL
3.13.1 source SHA-256 and the exact installed Homebrew dependency versions in
`native-dependencies.json`, then builds an arm64/macOS 27 shared library with
four compiler jobs by default (`NATIVE_JOBS` overrides that limit). Generated
files stay under `deps/downloads/preview/`; the native installation prefix is
`deps/downloads/preview/install`.

External library autodetection and optional drivers are disabled, then the
needed libraries and drivers are enabled explicitly. This avoids the GPL
Poppler and x265 dependencies of the ordinary Homebrew GDAL build. GEOS remains
a separate dynamic library, as required by ADR 0007. The resulting native
closure is rejected if it contains a library outside the pinned allowlist.

The native GDAL drivers include GeoTIFF/COG, MEM/VRT, PNG, JPEG, WebP, WMS/XYZ,
HTTP and raw raster formats, plus GeoJSON, Shapefile, SQLite/GeoPackage and CSV.
Other GDAL raster formats, such as JPEG 2000, NetCDF and HDF, are not included in
this preview. Vector import also uses the separately bundled DuckDB spatial
extension; this driver list does not describe that extension's capabilities.

Stage the libraries into a copied app bundle before signing:

```sh
python3 scripts/bundle-preview-native.py \
  --prefix deps/downloads/preview/install \
  --app 'dist/Better Cartography.app' --report /tmp/native-bundle-audit.json
```

The helper copies and relocates only the verified native dylib closure into
`Contents/Frameworks`. It copies GDAL data and the **full** installed PROJ data
directory, including datum grids and their attribution/license files, into
`Contents/Resources/gdal` and `Contents/Resources/proj`. Full grids preserve the
transformations available during M1 acceptance. The app must configure these
resource directories before its first engine or GDAL operation.

`Contents/Resources/native-dependencies.json` records versions, source hashes,
original binary hashes and relocated hashes before signing. Paths in this
distributed manifest do not expose the builder's workspace. Native licenses,
Homebrew formulas/receipts, complete pinned GEOS source for replacement, and
the JPEG IJG notice/source accompany the app under `Resources/licenses/native`.
GEOS can be rebuilt from that source and its two dylibs replaced with compatible
versions; the replacement dylibs and app must then be ad-hoc signed again.
Third-party libraries remain under their own licenses rather than `app/LICENSE`.

The official DuckDB spatial extension contains its own static native dependencies,
including a separate GEOS copy. Their exact sources and notices are recorded in
`spatial-notices.json` and the collected `licenses/embedded/spatial-native` inventory.
Replacing the external GDAL closure's GEOS dylibs does not replace that embedded copy.
DuckDB verifies the official extension's signature; rebuilding/replacing the embedded
copy and the production extension trust policy remain part of #71's distribution work.

The parent packager owns the app/engine/Swift dependency notices, the exact
official DuckDB extension, the runtime flag and final code signing. Do not
rewrite or re-sign the official DuckDB extension as a native dylib: DuckDB
checks its own signed payload in addition to the Mach-O linker signature.

After staging and signing, run:

```sh
python3 scripts/bundle-preview-native.py --app 'dist/Better Cartography.app' --verify-only
```

This verifies every native load path stays within the bundle or macOS system
libraries, rejects external rpaths, and checks required resources. It is not a
substitute for a clean-home/offline first-launch test, import and projection
checks, raster/XYZ/PMTiles rendering, or native smoke testing of the final app.
The preview is Apple silicon only and requires macOS 27. It is ad-hoc signed,
not notarized.
