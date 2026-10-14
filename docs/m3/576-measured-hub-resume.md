# #576 Measured Hugging Face byte resume

The owner authorized the approximately 4.5 GB qualification download in the
2026-10-14 takeover chat, recorded in
[#576](https://github.com/johnymontana/better-cartography/issues/576#issuecomment-6171468964).
Both modes used the public pinned `mlx-community/Qwen3-4B-Instruct-2507-4bit`
`model.safetensors`, commit `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`:
2,263,022,417 bytes, SHA-256
`2a73c6c248601ab904e035548abd8e6abb65ea27dcb5f342fb0a8910eb44173f`.

These are actual network transfers on an Apple M3 Max, Mac15,8, 64 GiB RAM,
macOS 27.0.1 (26A434). The branch was based on `3dfa909e74413950a2ce6951e8c5a1487b6404bb`.
The tested app executable SHA-256 is
`4481dbef905315eb1718dd4774c11c7216bc17229f1b1ddbdd802e1bb6ce27bb`.
[Machine-readable results](576-hub-resume-results.json) also pin the transport and
qualification-test source hashes. Weights and generated build products are not committed.

| Mode | Saved bytes | Resume's first progress | Remainder written | Resume seconds | MB/s |
|---|---:|---:|---:|---:|---:|
| Task cancellation | 453,149,703 | 453,277,231 | 1,809,872,714 | 36.624221 | 49.4 |
| Fresh process after SIGKILL | 458,295,563 | 458,311,938 | 1,804,726,854 | 25.993359 | 69.4 |

The first transfers received HTTP 200. Each resumed transfer reached
`us.aws.cdn.hf.co` with its original `Range` intact, received HTTP 206, and had
`Content-Range` start at exactly the saved offset and total 2,263,022,417.
Both complete files matched the pinned SHA-256. The cancellation occurred after
11.921509 seconds; the process was killed after 10.093813 seconds. The process-kill
invocation intentionally exits 65 with a crashed test runner. A separate `xcodebuild`
process found exactly the surviving 458,295,563 bytes and passed the resume test.
The cancellation and resume invocations both reported `TEST SUCCEEDED`.

Committed log excerpts contain the relevant byte/range/timing/result lines:
[cancellation](576-hub-resume-cancel.txt), [expected kill](576-hub-resume-kill.txt),
[new-process resume](576-hub-resume-resume.txt). They omit signed CDN paths/query
strings, credentials and unrelated Xcode diagnostics. Test roots were disposable
`/private/tmp/bcarto-576-cancel` and `/private/tmp/bcarto-576-kill`; the user's model
store was untouched. The test deletes its completed partial after verification.

## Reproduction

Run `make bindings`, `make app` and `make app-test` from the branch, then from `app/`
run the following three invocations. The middle invocation deliberately kills only
its disposable test runner and must report a crash. Do not enable automatic test retries.

```sh
TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_CUT=0.2 \
TEST_RUNNER_CARTO_HUB_RESUME_DIR=/private/tmp/bcarto-576-cancel \
xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography \
  -destination 'platform=macOS' -configuration Debug -derivedDataPath build \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES -parallel-testing-enabled NO \
  test -only-testing:CartoAgentTests/HubResumeTests

TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_CUT=0.2 \
TEST_RUNNER_CARTO_HUB_RESUME_DIR=/private/tmp/bcarto-576-kill \
TEST_RUNNER_CARTO_HUB_RESUME_PHASE=cut TEST_RUNNER_CARTO_HUB_RESUME_KILL=1 \
xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography \
  -destination 'platform=macOS' -configuration Debug -derivedDataPath build \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES -parallel-testing-enabled NO \
  test -only-testing:CartoAgentTests/HubResumeTests

TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_DIR=/private/tmp/bcarto-576-kill \
TEST_RUNNER_CARTO_HUB_RESUME_PHASE=resume \
xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography \
  -destination 'platform=macOS' -configuration Debug -derivedDataPath build \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES -parallel-testing-enabled NO \
  test -only-testing:CartoAgentTests/HubResumeTests
```

The qualification-only transport observer reports the final response host, status,
request `Range` and response `Content-Range`. The shipping public initializer has
no observer and performs no logging. The deterministic redirected-CDN regression
checks those fields. The opt-in test now explicitly requires HTTP 206 and exact
range/total values as well as the previously required byte counts and digest.

Fresh matching bindings and `make app` passed. `make app-test` passed 156 native
app tests and 290 CartoAgent tests. Each real resume check passed one additional
opt-in test; the expected kill is not counted as a passing test. The engine code
is unchanged from the locally gated base. Exact merge CI remains the merge gate.

## Close-out

The historical pending #541 evidence is superseded by these measurements. The
owner-approved #42 resumable-download task and the #541/#42 changelog wording can
be updated when this PR lands. Fold this result into `docs/m3-status.md` in the
merge close-out, following the shared-status-file rule.

This qualifies byte-level transfer resume. It does not establish model quality,
native model-management acceptance, or actual 16 GB hardware qualification.
