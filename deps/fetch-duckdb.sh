#!/usr/bin/env bash
# Download the pinned libduckdb dylib and the extension files the app ships
# inside its bundle (signed at packaging time). Development builds do not need
# this: the `duckdb` crate compiles DuckDB from source and `INSTALL spatial`
# fetches extensions into ~/.duckdb on first use.
#
#   deps/fetch-duckdb.sh            # uses DUCKDB_VERSION below
#   deps/fetch-duckdb.sh 1.5.6
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
VERSION=${1:-${DUCKDB_VERSION:-1.5.6}}
PLATFORM=osx_arm64
OUT="$HERE/downloads/duckdb-$VERSION"
mkdir -p "$OUT/extensions"

echo "libduckdb $VERSION"
curl -fsSL "https://github.com/duckdb/duckdb/releases/download/v$VERSION/libduckdb-osx-universal.zip" -o "$OUT/libduckdb.zip"
(cd "$OUT" && unzip -oq libduckdb.zip && rm libduckdb.zip)

for ext in spatial httpfs parquet json; do
  echo "extension $ext"
  curl -fsSL "https://extensions.duckdb.org/v$VERSION/$PLATFORM/$ext.duckdb_extension.gz" \
    -o "$OUT/extensions/$ext.duckdb_extension.gz"
  gunzip -f "$OUT/extensions/$ext.duckdb_extension.gz"
done

echo "done: $OUT"
echo "The app sets  SET extension_directory = '<bundle>/Contents/Resources/duckdb'  before LOAD."
