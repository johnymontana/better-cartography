# Terrain projection lookup race (#490)

PR489's exact CI failed when an otherwise healthy terrain render could not find
`proj.db`. The first NULL lookup was classified as a missing resource; the
process-lifetime integrity registry then refused reuse of that recorded
identity, producing 23 further session failures. The original native reason was
not captured. A bounded standalone probe reproduced a concrete upstream lifetime
race that can supply the same invalid context search paths without changing any
resource file. The two-file correction is implemented and tested; its 11
focused projection tests pass. Full required-GPU/fixture workspace tests now pass (1,289 passed, eight ignored);
exact-current-base CI and a rebuilt native artifact remain pending.

## Observed evidence

| Observation | Actual result | What it establishes |
|---|---|---|
| Original exact CI, merge `313e864306fe55d533fe07d03cc3664b499a2950` | Session 260 passed, 24 failed, 3 ignored; engine test stage failed | The first nested-VRT render reported an unavailable database; later errors were restart-required identity refusals. CI remains failed. |
| One temporary diagnostic, same workspace feature union | 284 passed, 3 ignored; no native NULL or logger event | The failure was not reproduced. Exact source was restored; this is not acceptance. |
| Getter versus version-query probe, installed GDAL 3.13.1/PROJ 9.8.1 | After 23 getter calls and 47,600 version calls, only the user resource directory remained | Both Homebrew resource paths were lost. A private context using the observed list returned NULL and `Cannot find proj.db` (errno 2). |
| Default-context paired control under version-query stress | All 2,000 contexts matched the baseline path; 119,083 version calls; no native errors | Avoiding the borrowed search-path getter survived this fixed control. It does not test bundled/private path overrides. |
| Frozen correction, focused workspace projection filter | 11 passed, 0 failed, 0 ignored | Includes the new concurrent-default and startup-configuration tests plus the retained private missing/restored/restart control. This is a focused result, not full CI. |

Both native probes preserved the installed database's exact SHA-256
`ba59d662d0e3e4d46b3b43e72dba5d25b8bbd1e1441c80f03cb70572aa8862b4`
and inode 26043850. No global search-path setter, resource mutation, alternate CRS,
network download, or safety-registry change was involved. The observed short
probe durations describe bounded execution only; they are not performance results.
The [compact evidence directory](terrain-projection-lookup-evidence/README.md)
retains original logs, sources, commands, results and hashes.

## Mechanism and original-run limits

[GDAL 3.13.1's getter and version API](https://raw.githubusercontent.com/OSGeo/gdal/v3.13.1/ogr/ogr_proj_p.cpp)
use different locking scopes. Its default search-path getter tokenizes a borrowed
`proj_info().searchpath` pointer after PROJ returns. A concurrent version query
also calls `proj_info`.
[PROJ 9.8.1 rebuilds and frees that shared path buffer on each call](https://raw.githubusercontent.com/OSGeo/PROJ/9.8.1/src/info.cpp),
releasing its lock before the caller copies it. The application queried version
and search paths on concurrent terrain workers. The installed-library probe
captured the resulting truncated owned list and a subsequent failed database
lookup.

The original failure's diagnostic re-queried search paths after the NULL; it did
not retain the list copied when that context was created. A later healthy list
therefore does not rule out the reproduced race. Conversely, the original native
exception was discarded, so this record does not claim the exact historical
interleaving was traced.

Diagnostic02 preserved feature selection, profile, GPU/fixture requirements and
normal test parallelism, but used a direct binary launch with `--nocapture` from
the engine directory. Cargo normally uses the package directory and adds runtime
dynamic-library paths; local CI also adds its own environment variables. Those
historical runtime values were not fully recorded. Earlier CI test binaries were
separate processes and could not carry an in-process PROJ registry/context into
the session binary. No relevant CI-variable branch, shared installed-resource
mutation or session-test global configuration setter was found. No environment
cause is asserted from the passing diagnostic.

## Implemented correction and configuration contract

The correction changes only
[`carto-data::runtime`](../../engine/crates/carto-data/src/runtime.rs) and
[terrain projection context construction](../../engine/crates/carto-data/src/terrain/projection.rs).
Private terrain contexts no longer call `OSRGetPROJSearchPaths`. They receive
owned startup configuration through the existing native runtime:

- Initialized bundled resources take precedence over ambient CPL/environment
  configuration. Their owned `proj` directory is used explicitly.
- Without a bundle, CPL's `PROJ_DATA` value is used when present; `PROJ_LIB` is
  consulted only when `PROJ_DATA` is absent. The value is copied immediately and
  split with GDAL's tokenizer, preserving path order and empty-token handling.
- When both are absent, no search-path setter is called: the private PROJ context
  uses its native defaults.
- An explicit configuration yielding no paths, or more than 128 paths, is refused.
  An empty `PROJ_DATA` does not fall through to `PROJ_LIB` or native defaults.
  A configured but missing directory likewise does not trigger fallback to the
  other variable. These fail-closed edge cases are intentional behavior.

Configure paths before native work begins, using the bundled initializer or
startup CPL/environment configuration. A foreign caller's raw
`OSRSetPROJSearchPaths`-only override is not a supported configuration interface
for these private contexts. Configuration is not changed while workers run.
Owned configured paths remain with the context for diagnostics; default-context
errors identify native defaults instead of re-querying the unsafe getter.

Native version queries, selected operations, resource hashes, network-off policy
and the integrity registry are unchanged. The correction does not reset live
PROJ/GDAL state or clear a failed resource identity. Actual missing or changed
resources retain the accepted
[local-input integrity and restart contract](terrain-local-input-integrity.md).

## Current validation and remaining gates

The [frozen source manifest](terrain-projection-lookup-evidence/validation/source-before-tests.json)
and [focused receipt](terrain-projection-lookup-evidence/validation/focused-projection.json)
record the exact implementation and command. The workspace projection filter
passed 11 tests, including `default_context_lookup_survives_concurrent_native_version_queries`
(2,000 private default contexts under concurrent native version queries),
`startup_projection_paths_preserve_precedence_and_refuse_fallback`, and the
existing private database missing/restored/restart regression. The bundled
runtime test also now asserts precedence over invalid ambient configuration;
it passed in the full workspace suite, separately from the focused projection filter.

Formatting and strict all-target workspace Clippy passed. The first full
required-GPU/fixture run failed because the private worktree lacked the required
Alps fixture; its [failed setup receipt](terrain-projection-lookup-evidence/validation/workspace.json)
and log are retained. Fifteen existing verified terrain fixture files were
cloned from local CI, with matching source/destination SHA-256 inventories and
both window hashes checked against the committed recipe. No source or test
semantics changed. The unchanged-source retry passed **1,289 tests, eight ignored, zero failed**
with both GPU and terrain fixtures required. The
[pre-PR summary](terrain-projection-lookup-evidence/validation/pre-pr-result.json)
links all commands/log hashes, and the
[independent review](terrain-projection-lookup-evidence/validation/final-independent-review.json)
records the exact two-file source. Exact-current-base CI and native-artifact
validation remain pending after this pre-PR checkpoint.
The native probes do not replace those gates. PR489's failed run remains preserved;
its export correction still needs current-base CI and native closeout. No #320
timings, #476 native outcomes or other historical acceptance results are
transferred to a new artifact by this report.
