# #32 actual fixed-scale physical-DPI result

**PASS for the frozen sampling/layout protocol**, with zero failed samples. The first execution completed with exit 0; all 12 CLI commands and six actual exports succeeded. No thresholds were changed after execution. This is functional CPU-fallback export evidence, not a GPU, performance, native-interaction or human quality result.

```sh
python3 /tmp/m2-32-final-export/verify.py --execute /tmp/m2-32-final-export/run-01 --assessment-pair
```

The immutable CLI was `/tmp/m2-315-native/bin/carto-cd6496a`, SHA-256 `40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394`. Its source is `cd6496ac254fdb0a2ed7108165407174ee045351` (accepted export merge `a98be4e6d5aef806aeba04ad9a9265a6b1023048`). Each export stderr reports `warning: no Metal device`; Auto used CPU fallback. No build, GUI or timed benchmark was run.

The input `/tmp/m2-downstream-native/scaleblend.bcarto` was cloned and changed only through the typed scale command. Stored scale 100k selects the interior blend weight `ln(4)/ln(20) = 0.46275642631951835`, so both genuine generalization branches participate. The 3000×3000m extent on a 30×30mm page is physically 1:100000. The EPSG:2056 processing grid remains 129×131 at 30m. Outputs are 177², 354² and 709² at 150, 300 and 600 DPI.

| DPI | Samples | Maximum point residual, linear | Maximum local-bound utilization | Failures |
|---|---:|---:|---:|---:|
| 150 | 31,329 | 0.0069933 | 24.04% | 0 |
| 300 | 125,316 | 0.0075411 | 24.28% | 0 |
| 600 | 502,681 | 0.0073141 | 24.29% | 0 |

All **659,326 output samples** and referenced donor samples were exactly opaque and grayscale. World-file coefficients matched the literal extent and actual dimensions within the fixed 1e-9m bound; PNG density and matching CRS sidecars passed. No partial/nodata samples were excluded or renormalized. Interior, rim and the 300/600-DPI 256-pixel boundary buckets all passed (the 177-pixel output has no such interior boundary).

The separate common-physical-footprint comparison covered **62,658 footprints**, including the non-integer 177→709 rounding. After independently accounting for bilinear-centre versus area sampling, maximum residual was 0.0068574 at 300 DPI and 0.0053874 at 600 DPI; maximum local-bound utilization was 22.13% and 19.47%, with zero failures. Raw area/centre differences and exact bilinear-footprint bias are retained in `analysis.json` rather than hidden by resizing.

The frozen proof uses independently reconstructed weights, both donor and output sRGB encoding intervals (±2 codes), and separately declared backend/arithmetic terms. It is not a bitwise float proof or a replacement for the unchanged 1e-4 algorithm parity gate. The same-grid donor image comes from the actual graph: this independently verifies sampling/layout, not the generalization algorithms themselves.

## Engineering image inspection

`view_image` inspected all three 100k outputs and the optional 25k/500k pair. The pair uses the same 709² pixels, extent and physical 100k page; only stored generalization scale differs. These are controlled comparison images, not matched-scale 25k/500k printed products. The 500k image visibly suppresses short-wavelength texture, while the broad central light form, left dark flank and lower-right branching tonal structure remain recognizable. The 100k image is visually intermediate. No obvious rectangular tile break appears in these inspected images; the numerical boundary checks above are the actual sampling gate.

As a descriptive post-run measurement only, 406,790 of 502,681 pixels differ between the 25k/500k pair, with maximum 31 grayscale codes and identical opaque alpha. No acceptance threshold was derived from this value.

**Follow-up selected-landform engineering assessment passed.** Independent raw DEM cross-profiles establish R1 (eastern crest), R2 (western spur) and V1 (central valley) at repeatable EPSG:2056 locations. The paired images preserve those major forms while reducing fine texture at 500k; see `engineering-assessment.md`, `engineering-controls.json`, `paired-engineering-controls.png` and `independent-dem-profiles.png`. Official toponyms are neither required nor asserted. This qualitative engineering check is separate from #40's human/cartographer review. The untouched preparation template and numeric `analysis.json` retain their earlier pre-assessment status; this supplement records the completed descriptive-control review.

## Preserved evidence

The original four-file inventory, source/grid/preprocessing and managed hashes remain exact. All export package before/after hashes match; each scale clone differs in terrain settings only by its intentionally stored scale. All preparation files still match `preparation-manifest.json`; the copied plan remains the original pre-execution declaration.

- `commands.json`: exact invocations and exit codes, with stdout/stderr for each.
- `script-provenance.json`, `plan.json`, `source-after.json`: immutable executable/protocol and source proof.
- `package-before-export.json`, `package-after-export.json`, `*-document.json`: durable-state checks.
- `output-inventory.json`: PNG/PGW/PRJ hashes.
- `analysis.json`: full per-pixel and physical-footprint results.
- `results.json`: concise machine-readable execution and scope result.
- `scale100k-{150,300,600}.png`, `donor-grid.png`, `assessment-{25000,500000}.png`: actual outputs.
