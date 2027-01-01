# skia-bindings 0.153.3, patched for Better Cartography

This directory is the published `skia-bindings` 0.153.3 crate (rust-skia commit
`b7f043e0b1e2a850e702245de811f01df1f6b0ff`), copied unmodified from the `.crate` file, with
upstream's `LICENSE` from the same commit (the crate package leaves it out), and then changed
in two places (one for #95, one for iOS builds). Like upstream it is MIT-licensed, not covered by the repository's Apache-2.0
`LICENSE`. `engine/Cargo.toml` substitutes it for the crates.io crate through
`[patch.crates-io]`; `skia-safe` 0.153.3 depends on it as before.

It sits outside `engine/` on purpose: a path dependency there would be a workspace member
(linted, formatted and tested as ours) unless excluded, and CI's rust-cache keeps the build
artifacts of packages outside the workspace root only, so under `engine/` every CI run would
rebuild it and, after it, `skia-safe` and everything that links Skia.

## The change (#95)

`build_support/binaries_config.rs`: `commit_to_cargo` calls `localize_private_externs` (at the
bottom of the file, below the "not upstream" line) before it emits the link directives.
Apart from the iOS guard described further down, nothing else differs from upstream;
`git log -p -- vendor/skia-bindings` shows the diff against the verbatim copy.

**Why.** The glue in the prebuilt `libskia-bindings.a` (`bindings.o`, `paragraph.o`) is
compiled with `-fno-rtti`, so clang gives each object its own weak private external (hidden)
copy of the typeinfo for the libc++ exceptions its inline code throws: `std::exception`,
`logic_error`, `length_error`, `bad_alloc`, `bad_array_new_length` (`__ZTI…` and `__ZTS…`).
ld64 prefers a definition from an object file over the one exported by libc++abi.dylib, so in
every binary that links Skia (the `carto` CLI, the app through `libcarto_ffi.a`, and the
`carto-render`, `carto-session` and `carto-ffi` test binaries) DuckDB's
`catch (std::exception &)` sites compared against Skia's copy and missed every exception
DuckDB threw. DuckDB errors then reached Rust as "Invalid Error: Unhandled exception in
ExecuteTaskInternal" (or "prepare is null"), bound parameters inside spatial functions failed
to prepare, a failed statement left its transaction open so the next statement failed too,
macros with untyped parameters could not be created, and a syntax error escaped DuckDB's
statement extraction and aborted the process ("Rust cannot catch foreign exceptions").

**What it does.** On a macOS host building for macOS or iOS (`*-apple-darwin`, `*-apple-ios`,
`*-apple-ios-sim`; see *iOS targets* below), if `nm -m libskia-bindings.a` shows any
defined `private external` symbol, the build script extracts the archive (`ar x`), relinks
each member on its own with `ld -r` and repacks the members in order (`libtool -static`).
`ld -r` turns private externals into local symbols unless it is given
`-keep_private_externs`: each object keeps its copies for its own use and the rest of the
binary resolves to libc++abi. The exported `C_*` entry points are plain externals and are
not affected (1 022 defined externals before and after, 62 private externals before, none
after). The tools run through `xcrun`, so Xcode's `ar`, `ld`, `nm` and `libtool` are used
whatever comes first in `PATH`. An archive without private externals is left alone, and a
failing tool fails the build: an unpatched archive would link but break DuckDB.

## iOS targets

The iOS engine build (`scripts/build-engine-ios.sh`) links the same Skia glue and the same
DuckDB into one binary, so it needs the same treatment.

- `localize_private_externs` runs for `aarch64-apple-ios` and `aarch64-apple-ios-sim` as it
  does for macOS (`is_mach_o_target`). Measured on the prebuilt simulator archive
  (`…-aarch64-apple-ios-sim-ganesh-jpegd-jpege-metal-pdf-textlayout`) on 2026-12-31: no
  private external left, 90 symbols marked "was a private external", 894 exported `C_*`
  entry points, the same three numbers as the macOS archive of that day. The device archive
  goes through the same code; it was not measured.
- `build.rs` calls `binaries_config::refuse_in_tree_source_build` before upstream's
  from-source fallback. Upstream falls back to a full Skia build when the prebuilt archive
  cannot be downloaded, and that build downloads the Skia sources into `skia/` under the
  crate directory, which here is `vendor/skia-bindings/skia` inside the repository. For an
  iOS target the build now fails with a message instead (network, or `SKIA_BINARIES_URL`
  pointing at a local copy); `CARTO_SKIA_ALLOW_SOURCE_BUILD=1` restores upstream's
  behaviour. Other targets are unchanged.

To check an iOS archive (the build-script output is under the target's own directory):

```sh
cd engine
nm -m target/aarch64-apple-ios-sim/*/build/skia-bindings-*/out/skia/libskia-bindings.a \
  | grep 'private external' | grep -vc 'was a'      # 0
```

## Checking it

```sh
cd engine
nm -m target/debug/build/skia-bindings-*/out/skia/libskia-bindings.a | grep ZTISt9exception
#   … non-external (was a private external) __ZTISt9exception   (once per object)
nm -m target/debug/carto | grep ZTISt9exception
#   (undefined) external __ZTISt9exception (from libc++)          the one every object uses
#   … non-external __ZTISt9exception                              the local copies, twice
target/debug/carto sql --db /tmp/x.duckdb "SELECT CAST('abc' AS INTEGER)"
#   Conversion Error: Could not convert string 'abc' to INT32
cargo test -p carto-session -- duckdb bound_parameters untyped a_failed_statement
```

The `carto-session` tests `duckdb_errors_keep_their_message`,
`a_failed_statement_does_not_fail_the_next_one`,
`bound_parameters_work_inside_spatial_functions`,
`macros_with_untyped_parameters_can_be_created` and
`style_sql_warnings_carry_duckdbs_message`, and the `carto-ffi` test
`style_sql_warnings_carry_duckdbs_message_through_the_engine`, fail without the patch. CI's
CLI smoke checks `carto sql` prints DuckDB's own message.

## Upgrading skia-safe

The patch applies to exactly this version: when `skia-safe` moves to a release that needs a
different `skia-bindings`, cargo prints "Patch `skia-bindings v0.153.3 …` was not used in the
crate graph" and builds the unpatched crate, and the tests above fail. To re-apply:

1. Comment out the `[patch.crates-io]` entry, bump `skia-safe`, and `cargo fetch`.
2. Replace this directory with `~/.cargo/registry/src/*/skia-bindings-<version>/` (leave out
   `.cargo-ok`) plus rust-skia's `LICENSE` at the commit `.cargo_vcs_info.json` names. Keep
   `.cargo_vcs_info.json`: the build script reads the upstream commit from it to choose the
   prebuilt Skia binaries to download, and without it builds Skia from source. Commit that
   copy on its own.
3. Check whether the new prebuilt archive still has the problem:
   `nm -m <OUT_DIR>/skia/libskia-bindings.a | grep 'private external' | grep -v 'was a'`
   listing `__ZTISt9exception`. If it does not, drop the vendored crate and the patch entry.
4. Otherwise re-apply the change to `build_support/binaries_config.rs` (three imports, the
   call at the top of `commit_to_cargo` and the functions below the "not upstream" line,
   which include `is_mach_o_target` and `refuse_in_tree_source_build`) and the one call in
   `build.rs` just before "STARTING A FULL BUILD", copy this file, restore the
   `[patch.crates-io]` entry, and run the checks above.
