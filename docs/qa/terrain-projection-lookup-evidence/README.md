# Projection lookup race evidence (#490)

The files in this directory retain four distinct observations; none is relabelled
as another run's acceptance:

- `failed-ci/`: original PR489 engine failure at tested merge
  `313e864306fe55d533fe07d03cc3664b499a2950`, base
  `27c11e7cea2f54e5bd316fcd413a92514e8cc9e1`, head
  `fa805fe2aa02bf15b88b1be2c0b41120537b7378`, tree
  `fbd2f083bd23d8cfdbb7bcd77d9b9052277bfef5`.
- `stopped-diagnostic/`: package-only selection began rebuilding different native
  dependency variants; it was stopped before executing tests and source was restored.
- `diagnostic/`: one instrumented same-feature session binary passed 284 tests,
  with three ignored, and produced no NULL event. It did not explain or waive the
  original failure. The temporary logging patch was removed byte-for-byte.
- `probe-race/` and `probe-control/`: exact source, historical runner, compiler
  command, output and integrity receipts for the bounded installed-library pair.
  The race dropped valid search paths and caused a NULL lookup. The control
  avoided that getter and completed all 2,000 database lookups under version-query
  stress. These are mechanism probes, not product acceptance or benchmarks.

`validation/` adds the tested two-file source manifest and actual 11/11
focused projection result, passed formatting/Clippy receipts, and the failed
first full-workspace fixture-setup attempt. The verified fixture clone is recorded;
the unchanged-source retry passed 1,289 tests with eight ignored and GPU/fixtures
required. Exact-current-base CI and native-artifact validation remain pending.
The original failure, diagnostic and probe payloads remain byte-identical.

`run.py` files are exact historical wrappers with the original machine's paths;
do not overwrite those evidence directories. To repeat the small C++ probe on a
matching GDAL 3.13.1/PROJ 9.8.1 installation, build a copy into a new temporary
output directory with `clang++ -std=c++20 -O0 -g probe.cpp -o probe` and the flags
from `pkg-config --cflags --libs gdal proj`. Record the installed database's hash
and inode before/after, the full command, library versions, stdout/stderr and exit
status. No installed database or global configuration is changed by either C++
program. The race stops on its first path mismatch, one million getter calls or
ten seconds; exit 2 denotes a reproduced mismatch. A run with no mismatch is an
unexercised race, not a proof of safety. The control requires all 2,000 successful
lookups within its ten-second loop bound; its count is not reduced to obtain a pass.

The scripts, receipts and logs are small enough to retain in Git. Native binaries,
installed databases, process lists, source snapshots and build caches are excluded.
`copy-provenance.json` records exact origins; `manifest.json` covers the retained
payloads. See [the report](../terrain-projection-lookup.md) for contract and limits.
