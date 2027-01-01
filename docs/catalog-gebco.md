# GEBCO coastal windows

In **Catalog → Elevation**, choose GEBCO 2026, an area, the ice-surface or sub-ice edition variant and whether to include source types. Review the request and credits before **Add to Map**. The four dataset IDs are `gebco.2026-surface`, `gebco.2026-surface-tid`, `gebco.2026-sub-ice` and `gebco.2026-sub-ice-tid`. A saved layer keeps its choice.

### Reading the grid

[GEBCO_2026](https://www.gebco.net/data-products-gridded-bathymetry-data/gebco2026-grid) covers land and seafloor globally on a 43,200 by 86,400 grid of 15 arc-second cells. A longitude/latitude rectangle selects every intersecting cell on the original EPSG:4326 grid. For a polygon or corridor the numeric product uses its enclosing rectangle. The grid is a compilation. Resolution, source quality and vertical references vary. Heights in metres are positive upwards relative to assumed mean sea level. Shallow-water datums may differ. Check the [regional errata](https://www.gebco.net/data-products/gridded-bathymetry-data/data-set-errata).

**Never use this grid for navigation or safety at sea.** Zero, positive heights and negative depths are all valid. None defines a water mask. The import takes the published mosaic as supplied, without changing the shoreline, flattening water, applying a datum correction or stitching in another DEM. Ice surface is the default. Sub-ice gives bed elevations in Greenland and Antarctica. A land code there cannot show that the bed was measured.

The optional Type Identifier (TID) records the source category assigned to each cell. Direct categories 10–17 include soundings and optical observations. They cannot certify the accuracy of an individual depth. Categories 40–48 are indirect in the edition table. Code 70 means mixed sources, 71 unknown, 72 steering points, 0 land and 127 missing. Unknown or mismatched evidence must not be interpreted as direct measurement. Numeric exports retain native samples, without interpolation of TID codes.

### Download and local storage

The public [CEDA distribution](https://data.ceda.ac.uk/bodc/gebco/global/gebco_2026) supplies two 7,466,018,396-byte NetCDF-4 elevation files and one 3,733,523,740-byte classic NetCDF source-type file. The app reads validated ranges for coordinates and data. Requested byte positions can reveal the area. Planning is offline. A 1° square with both bands needs 494 requests before retries. Select at most 8,192 columns, 1,024 rows and 1,048,576 cells per Add. Split a wider area into smaller windows. If the server ignores ranges or the edition changes, Add stops.

The eight-tile zipped GeoTIFF alternatives weigh 4,241,629,269 bytes (surface) or 4,394,854,287 bytes (sub-ice), plus 96,150,976 bytes for TID. Even a small area would require the whole archive with a full-archive client. This importer never falls back to those downloads, the zipped NetCDF or Esri ASCII archives. WMS imagery is suitable only as a preview.

For a reproducible offline example use typed bounds **−1.8, 50.7, −1.2, 50.73333333333333**. The bundled Solent window holds 144 columns by 8 rows. The three extracts under `engine/crates/carto-catalog/assets/gebco` are the raw bytes at zero-based rows 33,768 through 33,775 and columns 42,768 through 42,911 from those three pinned objects. They were fetched with exact conditional ranges and checked for length, ETag and Content-Range. The two elevation variants agree here. For offline registration tests, the adjacent header fixtures contain the first 21,596 bytes of the ice-surface object and 6,940 bytes of the TID object. The two elevation headers are identical, but their object URLs and strong validators differ. The sample includes 50 positive values with optical category 16. These records show why a sign test cannot replace source information.

### Edition and credit

GEBCO Bathymetric Compilation Group 2026 (2026). The GEBCO_2026 Grid - a continuous terrain model for oceans and land at 15 arc-second intervals. NERC EDS British Oceanographic Data Centre NOC. [DOI 10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa](https://doi.org/10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa).

The April release is public domain with acknowledgement. Credit the source, describe modifications accurately and avoid implying endorsement by GEBCO, IHO or IOC. The raw TID header truncates the DOI to end in `036f`. The official DOI ends in `036fa`. The application pairs the exact reviewed files by edition, layout, header and per-object validators. It never accepts a DOI prefix match as evidence.

### Inspect and export

Select one imported layer and ask the local Assistant “Which depths here are measured?” to count categories over the saved window. The Assistant can only read the current selection. In **Source**, use **Export Numeric GeoTIFF** to create a new file. Band 1 stores signed Int16 metres. Band 2, when present, stores exact source codes as Int16. Both use −32767 as the missing value because GeoTIFF shares one nodata marker. The source TID missing code 127 maps to that marker. The map uses a separate projected processing grid of approximately 464 metres per cell.

Use `carto catalog gebco-evidence <project> <layer-id>` for the same local evidence and `carto catalog export-gebco <project> <layer-id> <new-file.tif>` to export it. Neither command transfers data. Export refuses an existing destination.
