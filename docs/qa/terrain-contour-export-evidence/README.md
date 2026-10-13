# #488 compact evidence

Both declared labelled-contour maps exported at the unchanged 160 × 100 mm,
300 DPI recipe (1890 × 1181). Both **index and intermediate rules contain labels**.
The final functional CLI SHA-256 is
`e64b7391bf07d69ea05ea5213a49ac0beff66870c51dcc67c34c54c9ca9e54fb`;
its runtime source manifest is preserved separately from the final equivalent
Clippy predicate correction. All limits remain 32 MiB rows + 32 MiB expansion,
64 MiB shared reservation, with original per-value and 32-symbol caps.

- [Source and contract](source.json): base/current source hashes, original runtime manifest and the later one-line equivalent predicate correction.
- [Attempts and checks](attempts.json): preserved failed attempts, overlapping focused filters, final formatting/strict Clippy and workspace **1,311 passed / 8 ignored / zero failed**, with GPU required and fixture receipts. This is pre-PR validation; exact CI remains pending.
- [Replay](replay.json): actual commands' original receipt hash, recipe, both styles, inventories, dimensions/georeferencing, warnings and Alps byte-exact comparison.
- [Alps PNG](outputs/Alps%20visual.png) and [Somme PNG](outputs/Somme%20visual.png): untouched actual outputs; adjacent PGW/PRJ files retain georeferencing.
- [Output inspection](inspection.json), [Alps detail](outputs/Alps%20detail.png) and [Somme detail](outputs/Somme%20detail.png): root's whole-page and unscaled crop review. Label suppression remains Alps14/38 and Somme9/41; no claim that every feature is labelled. RGB-on-white output is not an alpha measurement or native-GUI proof.
- [Source reviews](reviews.json): bounded independent reviews; their historical in-progress status/notes remain unchanged. The current report incorporates the later terminal results.
- [Impact on #320](impact-on-320.md): the original 88 preview / 44 export / 3 memory / 18 cancellation attempts remain at501f439. This fix creates no replacement performance measurements or latency-waiver claim.
- [Raw index](raw-index.json) and [archive receipt](archive.json): SHA-256/size for every retained raw item and the local gitignored archive's immutable initial and additive inventories. Paths identify local artifacts; this bundle does not promise a publicly hosted raw archive.

`manifest.json` hashes every public payload except itself. Normalized receipts
replace local prefixes with artifact tokens while preserving hashes of the
unmodified original. The raw archive retains those originals, logs, diagnostics,
prior images and failures; executables, source assets and private database copies
are intentionally excluded. Original fixture/package inventories remain in replay.json.

To reproduce the functional comparison, use copies of the declared Alps/Somme
visual packages, preserve their source/grid/terrain graph, apply the recorded
style to both rules, and invoke the recorded shared CLI export at 160×100 mm /
300 DPI with world/CRS sidecars. Compare inventories and output metadata, retain
warnings, then inspect the pixels. The public bundle is an evidence package, not
a self-contained source-data distribution; repository-fetched DEM data and the
retained local package preparation records remain prerequisites.

Native verification of the corrected app and exact-current-base CI are pending
at this source checkpoint and will be recorded on the PR/qualification closeout.
No algorithm, workload, memory cap, numerical tolerance or performance threshold
was changed to obtain these results.
