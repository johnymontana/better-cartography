# Pinned adjacent terrain tiles

`tiles.json` describes two adjacent 256×256 Terrarium PNGs in the Swiss Alps.
The recipe pins S3 object version IDs, sizes and SHA-256 hashes. Source downloads
total 271,837 bytes. No images or generated scalar data are committed.

```sh
python3 testdata/terrain/fetch_tiles.py          # list only; no network
python3 testdata/terrain/fetch_tiles.py --fetch  # explicit bounded acquisition
python3 testdata/terrain/fetch_tiles.py --verify # offline hashes, RGB heights, seam oracle
python3 -m unittest discover -s scripts/tests -p 'test_terrain_tile_fixtures.py'
```

Files go to ignored `testdata/downloads/terrain/tiles`; `--root` selects another
location. The fetcher refuses changed existing files and publishes each download
only after its size and hash match. It independently decodes RGB8 PNGs with CRC,
filter and bounded inflate checks. The scalar mosaic is row-major little-endian
Float32 metres, 512×256 pixels, all valid. The exact decoding formula is
`(R*65536 + G*256 + B - 8388608)/256`. Zero and negative heights remain valid.

The west/east tile centers at (128,128) encode exactly 2978.7890625 and
1885.84765625 metres. At the common boundary, global pixel-corner coordinate
(256,127.5), the four horizontal samples and point-cubic weights `[-1,9,9,-1]/16`
yield `8329267/4096` metres. Neighboring edge pixels represent different physical
centers; their elevations must not be forced equal. These are decoding/sampling
truth values, **not surveyed heights** or an accuracy claim about the source DEM.
The existing GLO-30 fixture remains a separate source/known-height check.

Pixel-corner affine metadata is EPSG:3857; the 38.21851414258813 metre pixel width
is projected distance, not local ground resolution. The source service identifies
both tiles as derived from `eudem/eudem_dem_5deg_n45e005.tif`. No vertical datum is
inferred. Version IDs are acquisition metadata; persisted terrain sources should
use managed, content-hashed tile members rather than credential/query-bearing URLs.

Attribution: **Mapzen Terrain Tiles; produced using Copernicus data and information
funded by the European Union — EU-DEM layers.** Accessed 2026-10-11 through the
[AWS Open Data Registry](https://registry.opendata.aws/terrain-tiles/).
The manifest pins the upstream [format and attribution documentation](https://github.com/tilezen/joerd/tree/0b86765156d0612d837548c2cf70376c43b3405c/docs).
See the [EEA EU-DEM catalogue](https://www.eea.europa.eu/en/datahub/datahubitem-view/d08852bc-7b5f-4835-a776-08362e2fbf4b)
and [Copernicus data policy](https://land.copernicus.eu/en/data-policy).
Modifications are channel decoding to scalar metres and concatenation of adjacent
tiles; no datum conversion or official endorsement is implied.
