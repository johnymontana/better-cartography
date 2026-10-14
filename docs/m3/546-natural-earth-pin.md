# #546 Pin the Natural Earth fixture fetch to a revision with checksums

Before this change, `testdata/fetch.sh` downloaded Natural Earth from the `master` branch of
`nvkelso/natural-earth-vector`. A file that was already present was trusted without a check.
If upstream had changed, `carto eval validate` would fail with `input_checksum`, and goldens
could drift, for a reason unrelated to the change under test.

## What shipped

Shell, one committed record, one Python unittest and docs. Nothing changed in Rust, Swift,
the `Makefile` or `.github/workflows/ci.yml`. The CI step "Fetch Natural Earth fixtures" and
`make fixtures` still run `testdata/fetch.sh` unchanged.

- `testdata/fetch.sh`
  - `REV=ca96624a56bd078437bca8184e78163e5039ad19`, and
    `BASE=https://raw.githubusercontent.com/nvkelso/natural-earth-vector/$REV/geojson`.
  - Every requested file is checked against `testdata/natural-earth.sha256` on every run,
    whether it was already present (`verified <name>`) or was just downloaded
    (`fetched <name>`).
  - A download goes to `.<name>.geojson.part` with `curl --retry 3`, and is renamed into
    place only after it verifies. An EXIT trap removes a part file that failed.
  - On a mismatch the script exits 1. Stderr reads `testdata/fetch.sh: <name>.geojson
    <present but stale|downloaded with wrong bytes> (expected <hex>, actual <hex>)`, then the
    remedy: either delete the stale file, or upstream no longer serves the pinned bytes. Last
    comes how to move the pin.
  - The script never deletes or overwrites a present file. A name missing from the record
    fails before any download.
  - Three overrides exist for tests and byte-identity checks only: `NATURAL_EARTH_DIR`,
    `NATURAL_EARTH_BASE` (`file://` accepted) and `NATURAL_EARTH_SUMS`.
  - The arguments (`--10m`, `--tetons`) and the tetons call are unchanged.
- `testdata/natural-earth.sha256` (new): seven lines in `shasum -a 256 -c` format, the 110m
  files first, then the 10m files. The contents are exactly the round contract.
- `scripts/tests/test_natural_earth_fetch.py` (new, offline, 8 tests). CI's existing
  `unittest discover -s scripts/tests` step runs it. It checks:
  - the record's shape and order;
  - that the `sha256` of every `evals/tasks/*.yaml` Natural Earth input equals the record,
    including 001's `6866c877…`;
  - that `REV` is a 40-hex commit used in `BASE`, with no `/master/`;
  - that a fetch then a re-verify leaves the bytes and mtimes identical;
  - that wrong served bytes exit 1 with both hashes and leave neither the file nor a `.part`;
  - that a stale present file exits 1 with the delete hint and stays untouched;
  - that a missing checksum refuses to download;
  - that `--10m` fetches and verifies all seven files.
- Docs:
  - `testdata/README.md` gains a "Natural Earth revision" section covering the pin, the
    record, the overrides and the 8-step bump procedure.
  - `evals/README.md` lines 66–68 are reworded in place: the upstream was described as
    unpinned and now points to the record.
  - New `changelog.d/546-pin-natural-earth.md`.

## Resolved pin evidence (2026-10-14)

- `gh api repos/nvkelso/natural-earth-vector/commits/master` returned
  `ca96624a56bd078437bca8184e78163e5039ad19`, committed `2022-06-02T07:25:00Z`. There has
  been no upstream commit since.
- `gh api repos/.../git/trees/ca96624a…:geojson` gives blob ids for the seven files that
  equal `git hash-object testdata/natural-earth/*.geojson` on this Mac:
  - 1e6ab74c, 110m countries
  - 7e6a4ef9, 110m places
  - 0e92c5ba, 110m rivers
  - 1225bab8, 110m lakes
  - 5ebc66e2, 10m countries
  - 61a0d713, 10m rivers
  - 376fb028, 10m places
- `shasum -a 256` of those local files equals the record line for line. 110m countries is
  `6866c877…`, the hash `evals/tasks/001-import-and-style.yaml` pins.
- Tag `v5.1.2` carries the same bytes, per the planner's compare. The commit is pinned, not
  the tag.

## Verification (all run in the worktree)

- `bash -n testdata/fetch.sh`: ok.
- `python3 -m unittest discover -s scripts/tests -v -k natural_earth`: 8 tests OK. The full
  `discover -s scripts/tests` ran 99 tests, OK.
- `testdata/fetch.sh` and `testdata/fetch.sh --10m` against the existing directory:
  `verified` for all 4 and all 7 files.
- Two fresh network fetches, `NATURAL_EARTH_DIR=<empty dir> testdata/fetch.sh --10m`, into
  two separate empty directories, on 2026-10-14 at 04:39:53 and 04:39:57 MDT:
  - both printed `fetched` for all 7 files;
  - `shasum -a 256 -c testdata/natural-earth.sha256` in each directory gave 7 × OK;
  - `cmp` showed the two directories identical file by file;
  - no `.part` was left behind.
- `cd engine && cargo run -p carto-cli -- eval validate`: `ok` for 001 and the empty
  fixture, exit 0.
- `cargo test -p carto-cli --test eval`: 3 passed.
- `cargo test -p carto-render --test golden`: 35 passed, with no `skipped` line (the four
  110m files were present).
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` passed. The engine was untouched.

## Deferred / not done here

- `scripts/local-ci.sh <pr>` is the orchestrator's merge gate. It `cp -n`s this checkout's
  seven files, which hash to the record.
- Checksum verification inside `golden.rs` and `eval.rs` was left out by design. Eval
  validation already checks its inputs.

## Contract deviations

None. In the stale-file hint, the script prints the actual target path (`$NE/<name>.geojson`,
which is `testdata/natural-earth/...` by default) rather than a fixed string, so the hint
stays correct under `NATURAL_EARTH_DIR`.
