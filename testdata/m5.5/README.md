# M5.5 map-production fixture pack

The five cases in [manifest.json](manifest.json) specify inputs, coordinate systems, operation settings, expected results and units. They are the seed corpus for the [requirement matrix](../../docs/m5.5-requirements.json). Paths in the manifest are relative to the repository root.

Run from any checkout with Python 3. The default check works offline. The second command also uses locally installed GDAL to read the two TIFF sample locations.

```sh
python3 testdata/m5.5/check.py
python3 testdata/m5.5/check.py --gdal
```

The GDAL check uses `gdal_translate` to read one raw cell per TIFF, including the stored nodata value. It checks each pixel center against the recorded coordinates within 1e-9 source units for decimal rounding, compares the nodata cell to the band metadata from `gdalinfo`, and verifies the foot-to-metre conversion.

## Using the cases

| Case | Inputs and checks |
| --- | --- |
| Editorial | Join the synthetic observations in `editorial.csv` to the real GNIS town identifiers. An ambiguous key refuses a strict join. In the diagnostic preview three valid rows span both exact break values. Use a 6 pt radius at a value of 4 to check area-proportional symbols. For a real attribute example, classify the published area field in the NHD lakes. |
| Trail and visitor | The GPX file contains two walks on the equator. For each segment, compute arc length as 6,378,137 m times the longitude difference in radians. The segment break contributes no distance. A missing height leaves the profile incomplete. The three Montana GNIS points supply real trail names for an index, with NAD83 primary coordinates. The GPX is synthetic. |
| Study area | Supply EPSG:3857 for the WKT polygons and XY columns; coordinates are in metres. Their 5 × 10 m intersection, strict-interior and boundary-inclusive point sets and equal centroid distances have closed-form answers. Read one actual DEM void and one international-foot sample in the synthetic M4 TIFFs. |
| Multiscale | The two polygon rings follow the same seam in opposite directions. Replacing that seam with its endpoint chord moves it at most 1 m and leaves the combined 20 × 10 m area intact. Track both feature IDs and source hashes through representation changes. Real Snake River rows share a name across two NHD watersheds. |
| Faults | Load a truncated document and a WKT source with no declared CRS. Reconcile two revisions of a zero-padded key table after the specified manual edit. Seed a scratch export destination with the manifest's image and sidecars. A product test injects each listed failure and compares the originals byte-for-byte. The fixture verifier checks the inputs and the analytical expectations; the injecting harness belongs to each output implementation. |

## Source rights and reproducibility

The synthetic text inputs were authored directly for this pack and dedicated to CC0. Their committed bytes are the originals. The source table and SHA-256 digests in the manifest also identify the existing USGS Tetons extracts, their extraction scripts, and the synthetic M4 raster generator.

The Glacier trail names are three records from the archived USGS Montana names file. The manifest pins the original URL, byte count, SHA-256, columns and selection. Check a local copy against the recorded digest and reproduce the derived CSV with the following command.

```sh
python3 testdata/m5.5/check.py --gnis-source /path/to/MT_Features_20210825.txt
```

The reference set excludes production customer publications. Independent-reader round trips, native operations, target-hardware measurements, local-model trials and human reviews remain open in the requirement matrix. Compare product outputs with the frozen tolerances in the manifest. Changes to inputs or tolerances require an explicit revision of the pack.

## Additional geometry checks

[Geometry check fixtures and expected results](../../docs/geometry-check.md#native-verification) cover individual validity, collapsed parts, exact duplicates and shared edges in two synthetic CC0 files. They are exercised directly by the Rust geometry tests alongside the five original seed cases.

[Spatial join verification](../../docs/vector-processing.md#spatial-join-verification) uses the two CC0 GeoJSON copies of the study-area CSV shapes with explicit EPSG 3857 metadata. Values of 12 and null are synthetic. The offline checker verifies coordinates against both CSVs and computes inclusive and interior match counts independently using rectangle bounds.
