# #32 engineering landform comparison

**Selected-landform engineering assessment: pass.** The actual 25k and 500k settings show the intended reduction of fine relief texture while retaining the independently identified eastern crest, western spur and central valley. This is a documented engineering visual assessment of one fixed view. It is not #40's two-human/cartographer review or a numerical proof of all ridge/valley positions.

Both images use the same EPSG:2056 extent `[2608731.6749807, 1111122.39397941, 2611731.6749807, 1114122.39397941]`, 30×30mm page, 600 DPI and 709×709 pixels. Their physical layout is **1:100000**. Only the stored cartographic/generalization setting changes, from 25k (fine branch) to 500k (coarse branch). They are not matched-scale 25k/500k printed products. The fixed graph/grid, settings and exact commands are in the run's plan/documents/commands.

## Independent controls

Descriptive IDs do not require official geographic names. After the numerical protocol completed, the original hashed GLO-30 source was inspected independently through GDAL 3.13.1/PROJ with traditional-XY EPSG:2056→4326 transformation and bilinear source sampling. No Carto shading/generalization operation produced these cross-profiles. Controls were identified from the source DEM's height extrema and flanks, not inferred from shade brightness. This post-run qualitative selection changes no predeclared numerical threshold.

| Control | Centre EPSG:2056 (E,N), metres | DEM evidence | Paired-image observation |
|---|---|---|---|
| R1, eastern crest | 2611161.6749807, 1112622.39397941 | Centre 2381.0m; east/west profile endpoints 2201.3m/2073.8m, 480m each side | The main north–south crest and adjacent darker eastern flank remain continuous in the same marked corridor. Fine transverse corrugations on the western side diminish at 500k; the main form remains distinct from the central valley. |
| R2, western spur | 2609181.6749807, 1113042.39397941 | Centre 2159.5m; south/north endpoints 2101.8m/2058.6m, 300m each side | The light spur and darker lower flank remain recognizable at both settings. Small nearby gullies/texture merge into broader tones at 500k, without erasing the spur or visibly joining it across V1. |
| V1, central valley | 2609841.6749807, 1112622.39397941 | Centre 1695.2m; west/east endpoints 1973.4m/1856.4m, 480m each side | The valley corridor and its north-eastward bend persist between the western flank and eastern relief. Fine tributary texture is subdued at 500k; the broad opposing flanks and valley separation remain. |

`engineering-controls.json` contains every EPSG:2056 polyline point, metre offset, height sample and cross-profile. `independent-dem.json` retains a 101×101 raw-height inspection lattice at 30m. This coarse source inspection establishes form type and repeatable control locations; it is not a hydrological extraction or a sub-cell crest-displacement measurement.

## Figures and repeatability

- `paired-engineering-controls.png`: actual exports side by side at identical pixel/physical framing, with common R1/R2/V1 polylines and scale bars. Original export bytes are untouched.
- `independent-dem-profiles.png`: source-height cross-sections independently establishing the two crests/spurs and valley.
- `assessment-25000.png` / `assessment-500000.png`: unannotated originals, also inspected with `view_image`.
- `sample_dem.py`: reproduces independent numeric inspection using installed GDAL Python bindings.
- `engineering_assessment.py`: produces the control JSON and scientific comparison figures from those existing files (bundled Python/Pillow).

The three 100k DPI outputs were also inspected. They retain the same broad forms; their all-pixel/world-file/physical-footprint checks are documented in `results.md`. No clear strip/tile discontinuity was seen. The 25k/500k comparison has 406,790 changed pixels out of 502,681 and a maximum 31-code grayscale difference; this descriptive statistic is not an acceptance threshold or a landform-preservation metric.

This assessment covers the selected genuine terrain window and settings. It does not assert official toponyms, universal morphology preservation, actual Metal execution, performance, native editing behavior or final human aesthetic approval. All six CLI export diagnostics reported no Metal device. #40 remains separate.
