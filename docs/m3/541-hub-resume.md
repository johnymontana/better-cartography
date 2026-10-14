# #541 Resume interrupted Hugging Face model downloads from the interrupted offset

**2026-10-14 qualification update:** the owner-approved real cancellation and
two-process SIGKILL runs now pass; see the measured results appended below.
The pending-permission sections remain as the historical PR #570 record.

Follows #42 review round 3 (docs/m3/42-model-store.md, "Interrupted Hugging Face
download"). That round measured a 2.26 GB `model.safetensors`, cancelled at 20.7 %, that
restarted from byte zero.

## What shipped

All changes are in `app/Packages/CartoAgent` and are Swift only. Nothing changed in the
engine, the FFI, the CLI, the manifest or the UI.

- `Sources/CartoAgent/Install/HubTransport.swift`: `fetch` is rewritten.
  - Why bytes were lost: swift-huggingface 0.9's `downloadFile` uses a
    `URLSessionDownloadTask`. Its bytes sit in URLSession's `CFNetworkDownload_*.tmp` and
    reach the `.hub` `<etag>.incomplete` blob only in `didFinishDownloadingTo`. A cancel
    or a process kill discards that temporary file, so its `Range` request never has an
    offset.
  - Now `fetch` sends its own
    `GET https://huggingface.co/<org>/<name>/resolve/<commit>/<path>` with
    `Accept-Encoding: identity`. When the staging `<path>.partial` already holds bytes, it
    also sends `Range: bytes=<size(partial)>-`. It appends every chunk to the partial as
    the chunk arrives (`HubDownload`, a per-task `URLSessionDataDelegate`).
  - No `Authorization` header is sent, and neither `HF_ENDPOINT` nor `HF_TOKEN` is read.
    The host stays fixed.
  - How each response is handled:
    - 206: `Content-Range` must start at the staged offset, and its total (when the
      server sends one) must equal the catalog's `bytes`. Otherwise the fetch fails with
      `InstallError.transport` before any byte is appended.
    - 200 with bytes already staged means the server ignored `Range`. The partial is
      truncated to zero, progress reports 0, and the whole body is written. A 200 whose
      `Content-Length` differs from the catalog's `bytes` fails before writing and
      before the staged partial is truncated, at any offset (review round 1).
    - 416: nothing is written and `fetch` returns. The installer's size check then
      reports `sizeMismatch` and deletes the partial, so the next install starts the file
      afresh.
    - Any other status fails with `InstallError.transport("HTTP <status> for <final url>")`.
      Network errors also name the final URL, after the CDN redirect.
  - Redirects keep `Range` and `Accept-Encoding` explicitly and drop `Authorization`. A
    redirect that is not HTTPS is refused and fails the fetch with
    `HTTP 302 for <url>: refused the redirect to <target>, which is not HTTPS`.
  - Progress reports the partial's total bytes on disk (offset plus appended bytes).
  - A task cancel cancels the data task and throws `CancellationError`. The partial stays
    in place.
  - `init(store:configuration:)` defaults to `HubTransport.defaultConfiguration()`:
    ephemeral, no URL cache, `reloadIgnoringLocalCacheData`, a 60 s request timeout and no
    waiting for connectivity. `HubTransport(store:)` still compiles, so `ModelManagement`
    is unchanged.
  - `resolveURL(host:repo:commit:path:)` builds the same URL swift-huggingface builds.
  - `discard` now only removes the legacy `.hub` directory left by builds before #541, so
    that directory no longer counts toward `stagedBytes`. The `.hub` reuse of completed
    files is gone. A completed file is now a full-size partial, which the installer skips.
- The installer changes in one line (review round 1): its progress coalescing also emits
  when the reported bytes drop, so the transport's reset to 0 reaches the UI at once.
  Otherwise `ModelInstaller.run` is unchanged: it already used `size(partial)` as the
  resume offset and checks size and SHA-256 against the catalog before `goLive`. A process
  kill therefore resumes the same way a cancel does, because the bytes are already on disk.
- `Tests/CartoAgentTests/FakeHubProtocol.swift` (new) is a `URLProtocol`. It serves
  `InstallFixture.source/<path>` for a commit registered in a `Mutex` table, and records
  every request and the body bytes it served. Its behaviours:
  - `honoursRange`, `ignoresRange` and `status(Int)`;
  - `cutAfter(Int64)`: drops the connection with `URLError(.networkConnectionLost)`
    300 ms after the first N bytes. The delay lets the loading system deliver those bytes
    before the error;
  - `stallAfter(Int64)`: added for the cancel test.
- `Tests/CartoAgentTests/HubTransportTests.swift` (new) has 9 tests. Each test uses its
  own commit. They cover:
  - Request shape: the URL, GET, `Accept-Encoding: identity`, no `Range` when nothing is
    staged, and no `Authorization`.
  - A cut at 1 MiB fails with `.transport` naming the URL, keeps exactly 1 MiB and leaves
    the store untouched.
  - Resume after that cut. A brand-new `LocalModelStore`, `HubTransport` and
    `ModelInstaller` over the same root stand in, in-process, for a killed process. The
    retry sends `Range: bytes=1048576-` and is served only the remainder plus README.md.
    Its first progress report is the cut, and the install ends `.verified` with source
    `.huggingFace`.
  - A server that ignores Range: progress resets to 0 and then rises steadily, the SHA-256
    matches, and the install verifies.
  - 416 gives `sizeMismatch` and the partial is deleted.
  - 404 gives `transport("HTTP 404 for <url>")`.
  - A Content-Range total that differs from the catalog gives a transport failure, with
    nothing appended.
  - A 200 of the wrong length fails before writing.
  - `handle.cancel()` mid-file gives `.cancelled(partialBytesKept: small files + 1 MiB)`
    and keeps the partial. A later resume sends `Range`.
  - `discard` removes the legacy `.hub` directory.
- `Tests/CartoAgentTests/HubResumeTests.swift` is the opt-in network test.
  - It asserts that the second fetch's first progress report is at or above the kept
    bytes, and that the second fetch wrote exactly `file.bytes - kept`.
  - It logs `kept <bytes>`, `second fetch first report <bytes>`, the time and the
    throughput.
  - New `CARTO_HUB_RESUME_PHASE` values:
    - unset: both fetches run in one process;
    - `cut`: the first fetch only. It leaves `<CARTO_HUB_RESUME_DIR>/partial-<entry-id>-<path>`;
    - `resume`: the second fetch only, from that file.
  - `CARTO_HUB_RESUME_KILL=1` in the `cut` phase makes the test process `SIGKILL` itself
    at the cut instead of cancelling.

## Verification (deterministic, this branch)

```sh
scripts/check-agent-local-only.sh                  # agent local-only guard: ok
make bindings
cd app && xcodegen generate && xcodebuild -project BetterCartography.xcodeproj \
  -scheme BetterCartography -destination 'platform=macOS' -configuration Debug \
  -derivedDataPath build CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES test \
  -only-testing:CartoAgentTests/HubTransportTests -only-testing:CartoAgentTests/ModelInstallerTests
# 20 tests in 2 suites passed. With -test-iterations 5 (plus HubResumeTests, skipped): passed
cd .. && make app        # BUILD SUCCEEDED
make app-test            # 137 tests in 21 suites and 202 tests in 34 suites passed, TEST SUCCEEDED
```

The new tests were written first. Against the old `HubTransport` they do not compile,
because `init(store:configuration:)` did not exist. The old transport also deleted
`partial` before every fetch, so every resume assertion would fail.

## Measured Hugging Face run: pending owner permission for the ~2.3 GB download

These runs have not been done. Each mode downloads the 2 263 022 417 B
`model.safetensors` of `qwen3-4b-instruct-2507-4bit` once, about 4.5 GB for both modes.
A network run of that size needs the owner's permission. Only these runs meet Acceptance 1
(cancel, with sizes, timings and SHA-256) and Acceptance 2 (process kill).

Run them from `app/` after `make bindings`. First set:

`XCB='xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography -destination platform=macOS -configuration Debug -derivedDataPath build CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES test -only-testing:CartoAgentTests/HubResumeTests'`

```sh
# 1. Cancel at 20 %, resume in the same process.
mkdir -p /tmp/hub541-cancel
TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_CUT=0.2 TEST_RUNNER_CARTO_HUB_RESUME_DIR=/tmp/hub541-cancel \
  $XCB 2>&1 | grep -E 'HUB-RESUME|TEST (SUCC|FAIL)'

# 2. Process kill at 20 % (the runner crash is expected), then resume in a new process.
mkdir -p /tmp/hub541-kill
TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_CUT=0.2 TEST_RUNNER_CARTO_HUB_RESUME_DIR=/tmp/hub541-kill \
TEST_RUNNER_CARTO_HUB_RESUME_PHASE=cut TEST_RUNNER_CARTO_HUB_RESUME_KILL=1 \
  $XCB 2>&1 | grep -E 'HUB-RESUME|TEST (SUCC|FAIL)'
ls -l /tmp/hub541-kill
TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_DIR=/tmp/hub541-kill TEST_RUNNER_CARTO_HUB_RESUME_PHASE=resume \
  $XCB 2>&1 | grep -E 'HUB-RESUME|TEST (SUCC|FAIL)'
rm -rf /tmp/hub541-cancel /tmp/hub541-kill
```

What to expect:

- `kept N`, with N about 20 % of the file;
- `second fetch first report` at or above N;
- the second fetch writes `2263022417 - N` bytes, in roughly 80 % of round 3's 30 s;
- `sha256 … match`.

What only this run settles:

- Whether the `Range` header survives the 302 to the Xet bridge CDN
  (`us.aws.cdn.hf.co/xet-bridge-us/…`).
- Whether the CDN answers 206 rather than 200. A 200 still installs correctly, but from
  zero. Its first report would then be 0, and the test fails on purpose.
- The resume timing.

If the second fetch is slower than round 3's 75 MB/s, check the per-chunk
`FileHandle.write` in `HubDownload` first.

## Review round 1 (PR #570), 2026-10-14

- Cancel before the continuation is stored (must fix): a cancel that lands after the
  fetch's `checkCancellation()` and before `HubDownload.start` could complete the data
  task (`URLError.cancelled`) on the delegate queue while no continuation was stored, and
  the fetch then waited forever. `didCompleteWithError` now stores the result when there
  is no continuation (`State.completed`), and `start` resumes with it under the same lock
  instead of resuming the task. `aCompletionBeforeStartResumesTheFetch` drives that order
  directly; against the old `start` it exceeds its 60 s time limit, with the fix it
  passes. `cancellingBeforeTheFirstRequestIsServedNeverHangs` cancels 50 fetches at
  varying points against `stallAfter(0)`, then an install, and expects CancellationError
  and `.cancelled` every time.
- A 200 of the wrong length now fails before the partial is truncated.
  `aFullResponseOfTheWrongLengthFailsBeforeWriting` adds a 1 MiB cut followed by an
  `ignoresRange` server with a resized file; the partial stays 1 MiB.
- Redirect coverage: `FakeHubProtocol.Behaviour.redirectsToCDN(scheme:)` answers 302 to
  `<scheme>://cdn.fake-hub.test/<same path>` and adds an `Authorization` header to the
  new request. `aRedirectToTheCDNKeepsTheRangeAndDropsAuthorization` checks that the
  CDN request carries `Range: bytes=1048576-`, `Accept-Encoding: identity` and no
  `Authorization`, and is served only the remainder. `aRedirectToPlainHTTPIsRefused`
  checks the failure. Writing this test showed that a refused redirect through
  `URLProtocol` completes as an empty success without ever reaching `didReceive`, so the
  redirect delegate now records the failure and cancels the task itself. It no longer
  relies on the 302 being delivered.
- Progress across a restart: `theInstallerReportsARestartFromZeroAtOnce` checks that the
  installer's `.downloading` events for the weights are the cut, then 0, then the full size.
- Changelog: the fragment now says that resume was verified against a test server that
  honours Range and that the measured Hugging Face run is pending.

Verification for this round: `HubTransportTests` and `ModelInstallerTests` (25 tests in 2
suites) passed, and passed again with `-test-iterations 5`. `make app` reported BUILD
SUCCEEDED, and `make app-test` results are in the PR comment.

## Native check (person or GUI agent)

No UI changed (#503 owns the UI). This check needs no clicks, but it does need network
permission:

1. Run `make app`.
2. Run
   `"app/build/Build/Products/Debug/Better Cartography.app/Contents/MacOS/Better Cartography" -AgentProbe all -AgentProbePrepare YES -AgentProbeExit YES -AgentProbeModels /tmp/m541 <any .bcarto>`.
   Quit the app (`kill <pid>` or Cmd-Q) while it downloads the vision model's 3 GB weights.
3. Run `ls -l /tmp/m541/staging/models--*/*/`. It should show `model.safetensors.partial`
   holding the bytes reached so far. Note its size.
4. Run step 2 again. Within a few seconds, run the `ls -l` from step 3 again: the partial
   is at or above the size you noted, not back near 0. Let the run finish.
5. Open the newest
   `~/Library/Application Support/Better Cartography/Diagnostics/agent-probe-*.jsonl`.
   Expect `install.installed` and `install.state` `verified` for both models, and the
   vision model's `install.download` `durationMs` shorter than a full 3 GB transfer.

   Then delete `/tmp/m541`.

## Deferred

- The measured Hugging Face runs above (Acceptance 1 and 2) wait for the owner's
  permission to download.
- Re-ticking #42's "explicit resumable download" task and rewording
  `changelog.d/42-model-store.md` are the owner's call, once the measured run is recorded.
- URLSession resume data, Xet, metadata and listing calls, and any UI are out of scope.

## Contract deviations

- `FakeHubProtocol.Behaviour` has a fifth case, `stallAfter(Int64)`. The type also adds
  `bytesServed(commit:)`, `unregister(commit:)` and `parse(_:)`. All of these are
  additive.
- Transport failures are thrown as an internal `HubTransportFailure` (a `LocalizedError`),
  not as `InstallError.transport` itself. The installer's `describe` and its `.transport`
  wrapping then yield exactly `InstallError.transport("HTTP <status> for <url>")`.
  Throwing `InstallError.transport` directly would double the message: "The download did
  not finish: The download did not finish: …".
- `CARTO_HUB_RESUME_KILL=1` (cut phase only) is an addition to the shared environment.

## Ready to fold into docs/m3-status.md

### 2026-10-14: #541 Hugging Face byte-level resume

`HubTransport` now sends its own `Range: bytes=<staged size>-` request and appends to the
staging `.partial` as bytes arrive. A cancelled or killed Hugging Face download therefore
resumes from the interrupted offset. A 200 restarts the partial, a 416 ends in the
installer's `sizeMismatch`, and a mismatching `Content-Range` fails before writing. The
catalog SHA-256 still gates `goLive`. Deterministic coverage is `HubTransportTests`
(14 tests, using `FakeHubProtocol`). The measured Hugging Face cancel run and two-process
kill run wait for the owner's permission (docs/m3/541-hub-resume.md). #42's
resumable-download task stays unticked until then.

## Measured qualification completed — #576, 2026-10-14

The owner approved both real downloads in the takeover chat. On Apple M3 Max,
64 GiB, macOS 27.0.1, pinned weights of 2,263,022,417 bytes resumed from exactly
453,149,703 bytes after cancellation and 458,295,563 bytes in a new process after
SIGKILL. The CDN received the exact saved-offset `Range` and returned HTTP 206
with matching `Content-Range` in both modes. Only the remainders were written;
both files matched the catalog SHA-256. Resume durations were 36.624221 and
25.993359 seconds respectively. The process-kill runner crash was deliberate;
the separate resume process passed.

Full commands, source/build hashes, timings, safe log excerpts and assertions
are in [#576 evidence](576-measured-hub-resume.md) and
[machine-readable measurements](576-hub-resume-results.json). These results
supersede the historical pending qualification and permit the owner-approved
#42 task/changelog update when the measured-evidence PR merges.
