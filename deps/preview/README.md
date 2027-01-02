# Checking the bundled native libraries

The distributed app carries the shared libraries that `deps/native/build.sh macosx` builds from
pinned sources. See [docs/releasing.md](../../docs/releasing.md) for the whole build.

`scripts/bundle-preview-native.py` copies them into `Contents/Frameworks` and rewrites their load
paths. It refuses a library outside the set pinned in `deps/native/manifest.json`, and any load
path that leaves the bundle or the macOS system libraries. It also copies:

- GDAL's data to `Resources/gdal` and the **full** PROJ data directory, including the datum grids
  and their licences, to `Resources/proj`.
- Licences to `Resources/licenses/native`, with the complete GEOS source. GEOS is LGPL, so it
  stays a separate library that a user can rebuild and replace. The app must then be signed again.
- A record of versions, source hashes and binary hashes to `Resources/native-dependencies.json`.

DuckDB's spatial extension is compiled into the app and uses these same GDAL, PROJ and GEOS
libraries. The app contains no DuckDB extension file.

```sh
scripts/test-preview-native.sh        # the libraries alone, in a stand-in app
python3 scripts/bundle-preview-native.py --app 'dist/Better Cartography.app' --verify-only
```

Neither replaces a check of the finished app on a clean Mac.
