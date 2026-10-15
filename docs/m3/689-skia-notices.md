# #689 — pinned Skia dependency notices

The optimized M3 preview build reached notice collection, where Skia's Google
mirror for `GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator` returned HTTP 401 at
revision `169895d529dfce00390a20e69c2f516066fe7a3b`. The owner separately verified
the official GitHub repository serves that exact immutable revision with root
`LICENSE.txt` and `NOTICES.txt`. This branch contains no notice downloads or
fabricated cache entries.

The collector maps only explicit HTTPS URLs on `skia.googlesource.com` or
`chromium.googlesource.com` with the exact path
`/external/github.com/OWNER/REPO` (optional `.git` and trailing slash) to the
official GitHub repository. It retains the original 40-character revision and
reuses `Collector.upstream`: bounded, nontruncated tree responses, notice count
and size limits, Git blob SHA-1 verification, and root-notice requirements.
Credentials, ports, queries, fragments, encoded separators, traversal, malformed
owner/repository names and extra path segments are rejected before fetching.
Other valid Google repositories retain their existing Gitiles path and blob
verification. The source inventory retains the original DEPS repository/pin;
each file's `origin` records the actual pinned GitHub raw URL.

The initial regression found that the existing notice matcher omitted plural
`NOTICES.txt`. It now recognizes both singular and plural notices, so attribution
is retained alongside the root license.

## Verification

- Nine focused offline tests pass with synthetic license/attribution bytes. They
  exercise the real DEPS parser and collector routing, exact revision and file
  provenance, both allowed hosts, `.git` variants, unchanged non-GitHub Gitiles
  collection, invalid source/revision rejection, truncated trees, oversized
  notices and tampered blob rejection.
- Full Python infrastructure suite: 123 tests pass (exit 0), including the nine
  new regressions. The first sandboxed run failed four existing confinement
  tests at loopback `socket.bind` with `EPERM`; the authorized run with loopback
  access passed. No failed run is counted as a pass.
- `scripts/check-deployment-target.sh`,
  `scripts/check-agent-local-only.sh` and `git diff --check` pass.
- No Rust/Swift/native builds or GUI actions were run for this branch. There is
  no application, engine, model, renderer or capability-policy change.

The owner will gate the exact merge tree with local CI and repeat actual notice
collection/build/package checks before publishing #687. Offline fixture tests
establish routing and validation; they do not claim that the complete production
notice inventory has been fetched or that release assets exist. M3.1 and actual
16 GB qualification remain unchanged.
