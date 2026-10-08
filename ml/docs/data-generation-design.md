# Relief shading training data — design draft

Status: draft for M2 · 2026-10-08 · implements ADR 0005

## Goal

Train a U-Net that maps an elevation tile to a grey relief shading in the
style of the best curated output of our own pipeline plus human corrections,
without depending on data we cannot license.

## Inputs

| Source | Resolution | License | Use |
|--------|-----------|---------|-----|
| swissALTI3D (swisstopo) | 0.5–2 m, resampled to 10/25/50 m | OGD, attribution | Alpine terrain, the hardest case |
| Copernicus GLO-30 | 30 m | free, attribution | Global variety: deserts, plateaus, coasts |
| USGS 3DEP | 10 m (1 m where available) | public domain | North American ranges, karst, plains |
| Cantonal relief rasters (e.g. Schwyz, Schaffhausen) | varies | checked per dataset | Hand-made style examples, tier 3 |

Tiles: 512 × 512 cells with 64-cell overlap, at three map-scale classes
(1:25k, 1:100k, 1:500k equivalents) so the model learns scale-dependent
generalization. Elevation is normalized per tile (subtract min, divide by a
scale-class constant) and the scale class and light azimuth are fed as extra
input channels.

## Targets, in three tiers

1. **Algorithmic ground truth.** The M2 pipeline (generalization →
   multidirectional + local light adjustment → sky/AO → aerial perspective →
   curves) rendered with parameters curated per region and scale by a
   cartographer, not a single default. A parameter preset per region is
   recorded with every tile.
2. **Cartographer edits.** Reviewers correct tiles in the app using the
   layer/mask/curve stack and brush retouch; the app exports
   `(elevation, corrected shading, metadata)` triples into `ml/data/`.
   Every reviewed tile after M2 lands here. Edited tiles are weighted higher
   in the loss.
3. **Openly licensed hand-made reliefs**, aligned to their DEM by
   georeference, after a license check recorded in `ml/data/LICENSES.md`.

## Model

U-Net (5 levels, 32 base channels), L1 + multi-scale SSIM loss, random
rotations limited to ±15° (light direction matters), horizontal flips with
the azimuth channel mirrored. Train on tiers 1–3 with tier weights 1 / 3 / 3.
Validation on held-out regions (a Swiss canton, a Colorado quadrangle, a
Moroccan Atlas tile). Export with `coremltools`, 16-bit weights, test on the
ANE for tile throughput.

## Gate (end of M2)

Blind review by two cartographers, twelve unseen tiles each, NN output versus
the best algorithmic result. Ship in 1.0 only on a win or tie. Otherwise the
node stays behind an experimental flag and the dataset keeps growing.
