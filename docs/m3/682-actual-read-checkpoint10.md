# #682 measured read retry: facts arrived, answer failed

The actual ordinary read failed0/1, making the two checkpoint09/10 actual read
trials0/2. At d7fff439, focused checks passed88 tests in14 suites with no skips,
including real pinned processor/reuse checks; the runner was rebuilt with SHA256
ff97377c95b5edf4adbad275c1dc369e79e1b4526d7cbc52cdea4681621b48b7. Those
mechanism passes do not qualify actual task success. Exact receipts, full request
measurements, model/source/hardware/config identities, startup failure, actual
transcript and results are in [the JSON archive](682-actual-read-checkpoint10.json).
The two earlier compilation failures remain in682-schema-checkpoint10.json.

Run f927b964-cee2-452e-938f-99ed6b24174c lasted13.563 seconds in the persisted run
and16.092 seconds in the host process. It inspected the layer-list schema,
switched to document_data, read the actual layer list, and switched to that same
phase again. It produced no plan or answer. Two actual manifest calls and two
switch controls consumed four tool attempts. Actual model-template inputs were
2850,3005,3231,3517; the next proposed prefix needed3611 against3584 allowed by
the unchanged4096 context/512 reserve. Admission refused it truthfully. Final
revision38 and state were unchanged, with no effects, unknown or in-flight work.

The small actual layer result reached model context intact:448 compact JSON
bytes,691 delivered UTF-8 bytes, matching operation key, complete untrusted
fence, no truncation marker, and parsed payload exactly equal to the native
result. Delivered SHA256 is75962d4e5024c020228ee329eb2d47b5aa9a0d4597be30fdf78ae2eedf6bdf19.
Thus the names Tetons Lakes/Waterways were delivered; delivery did not constitute
an answer. This does not qualify oversized delivery#730 or answer accuracy.
Output-token usage was not retained and remains unavailable.

A separate startup attempt exited-5 before ready because the frozen executable
copy lacked its CartoAgent resource bundle. It is retained as setup failure,
not counted as a model attempt. The actual retry launched the hashed original
build location, with verified same-PID OS network denial. No failure is erased;
the new known admission failure does not explain checkpoint09's unknown reason.
Actual-model quality, full CI/native acceptance and16GiB qualification remain open.
