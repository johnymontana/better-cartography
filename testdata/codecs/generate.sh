#!/usr/bin/env bash
# Regenerate the synthetic PL-10 fixtures with the Mac release's GDAL.
set -euo pipefail
cd "$(dirname "$0")"

rgb=(-bands 3 -burn 32 -burn 96 -burn 192)
for codec in NONE LZW PACKBITS JPEG CCITTRLE CCITTFAX3 CCITTFAX4 DEFLATE LZMA ZSTD WEBP; do
    case "$codec" in
        CCITT*) pixels=(-bands 1 -burn 1 -co NBITS=1) ;;
        *) pixels=("${rgb[@]}") ;;
    esac
    gdal_create -q -of GTiff -outsize 16 16 -a_srs EPSG:4326 -a_ullr -1 1 1 -1 \
        -co COMPRESS="$codec" "${pixels[@]}" "$codec.tif"
done

for ext in webp png jpg; do
    gdal_create -q -outsize 16 16 "${rgb[@]}" "RGB.$ext"
done
