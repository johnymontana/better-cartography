# #312 actual CLI Final schedule discriminator

Functional checks completed with immutable CLI `/tmp/m2-315-native/bin/carto-cd6496a`, source `cd6496ac254fdb0a2ed7108165407174ee045351`, SHA-256 `40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394` (Debug workspace build from accepted #315; not a Release/performance run). Merged export is `a98be4e6d5aef806aeba04ad9a9265a6b1023048`. No builds, source changes or native UI actions were performed.

**All 18 typed CLI mutation/validation/export commands exited 0.** Each case used a fresh APFS clone of `/tmp/m2-312-native/local-sky-saveas.bcarto`; the original complete file inventory is byte-exact before/after. Every export's own package inventory is also byte-exact before/after. CLI preset/parameter commands were the only durable edits; source descriptors, fixed processing grid, preprocessing and managed source inventory/hashes remained equal to the original in all five cases.

The real immutable map exports are selected-layer transparent PNG plus PGW/PRJ, stored scale 1:25000, **120×120 mm at 300 DPI**, EPSG:2056 bbox `[2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941]` (3000×3000 m). All files decode as 1417×1417 RGBA8, with 2,007,889 opaque pixels and no transparent or non-gray pixels. PNG density is 11811 pixels/metre. World files and projection files are identical across cases; literal bbox/dimension-derived PGW coefficients match exactly. Pixel spacing is 2.117148906139732 m.

## Results

| Case | Durable settings | Observed result |
|---|---|---|
| Local | `QA 312 · Local` | Actual Final export succeeded; differs from Sky. |
| Sky baseline | `QA 312 · Sky`; radius 300 m; Preview 8 directions / 60 m; Final 32 directions / 30 m | Actual Final export succeeded. |
| Combined | `QA 312 · Combined` | Actual Final export succeeded; differs from Sky. |
| Sky Preview-only change | Only `preview.directions`:8→16, Final 32/30 unchanged | PNG file **and every decoded RGBA byte identical** to baseline. |
| Sky Final control | Preview 8/60 restored by independent clone; only Final 32/30→8/60 | **1,498,103/2,007,889 pixels differ (74.6108%)**; alpha/georeferencing exact. Max channel difference 11 RGBA8 codes; linear-light max 0.0918124969, RMSE 0.0145229738. These are descriptive differences, not error tolerances. |

The largest recorded discriminator control is output pixel (1119, 977), world (2611101.8231811235, 1112052.8809236584): Final 32/30 gives gray 237; Final8/60 gives 248; both alpha 255. Document-diff checks after stable-node normalization confirm exactly the declared Preview or Final fields changed; source/grid were fixed. Fresh CLI processes/packages prevent a cached prior exported image from explaining the Preview equality.

## Limits

Every export reported `warning: no Metal device` in the sandbox and therefore used the actual CPU-fallback path. This is **not actual-Metal evidence**; it does not replace the already recorded GPU algorithm gates. No export workload failed. The initial optional Pillow availability probe failed because Pillow is absent; analysis instead uses the saved standard-library PNG decoder with CRC/filter checks, and all image assertions passed.

This establishes actual exported-output independence from Preview-only settings and sensitivity to the declared Final schedule. **No independent known same-grid 8/60 numerical export reference was available.** Older #312 comparison PNGs use a different 97×91 grid, so comparing their hashes would be invalid. Do not label the changed-output control an independent numerical oracle or claim that it alone proves every ray/sample value. No native visible Preview→Final, timing, memory qualification or human visual signoff was performed; root owns those distinct gates.

## Reproducibility

- `run.py`: cloning, all typed CLI calls, source/physical-identity and read-only-export assertions (refuses to overwrite existing evidence).
- `commands.json`: exact argument arrays/shell commands and all exits; paired `*.stdout` / `*.stderr` retain diagnostics.
- `provenance.json`, `source-before.json`, `source-after.json`, `*-before-export.json`, `*-after-export.json`: binary and complete package inventories.
- `*-document.json`: exact durable terrain settings for each export; `number-8/16/60.json` are typed CLI parameter inputs.
- `cases.json`: all output paths, sizes and file hashes.
- `analyze.py` / `analysis.json`: independent PNG decoding, exact Preview comparison, discriminating Final statistics, document diffs and literal georeferencing checks.
- `result.json`: compact gate/limit summary.

No original fixture or existing native evidence was changed.
