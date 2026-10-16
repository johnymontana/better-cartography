# #683 Owner-directed cross-process cancellation

## Source checkpoint — uncompiled and unqualified

Base: accepted main `309747ffff55a3fb44821b1ade03ee5d45ea2989`.
The source draft implements the transport below under the reviewed CLI-host
authorization boundary. Only static Rust formatting/parsing and `git diff
--check` have run. No typecheck, build, cache seed, schema/binding generator,
test, model, GUI check, push, or PR has run here. No acceptance is claimed.

The accepted #497/#538/#563 journal supplies visibility and original-key replay
inspection. It does not transport cancellation. The #579 registry supplies exact
native registration ownership and physical leases independent of logical terminal
records. The accepted #331 pipe protocol owns the agent loop; cancellation must
not add a second loop, job registry, or generic command endpoint. Pending #506
adds bounded inspection/observation and same-process identity-bound cancellation;
its foreign-owner refusal stays intact until separately reviewed integration.

## Authority and ownership in the source draft

The explicit `carto job cancel <package> <job-id>` host command may use a narrow
local client. Model-controlled `Session::invoke`, `Session::cancel_job`, FFI
`Engine.cancel_job`, and the capability adapter retain their existing scope,
approval and same-process controller path. No model JSON field or command flag
turns journal facts into additional authority.

The transport trusts the operating-system account: both peers must have the same
kernel-reported effective UID. A fresh owner-only directory and socket restrict
filesystem access to that account. This does not isolate malicious code already
running as the same account. The socket provides only inspect-target/cancel for
an existing exact job; no start, retry, export path, shell or general invocation.
The journal's endpoint/nonce metadata is addressing, not bearer permission.

One listener is created lazily per existing registry and reused across Save As
journals. Each journal retains protocol-v1 addressing facts with its own random
owner nonce, original document UUID, actual session-incarnation UUID and registry
UUID. The immutable per-entry registration UUID and an additional fresh entry
nonce distinguish an old registration
from a replacement, even in a deliberate colliding-job-ID test. A bounded
inspect-target request obtains those actual owner facts; a cancel request repeats
the exact tuple. The owner validates every component and the entry's original
journal association in the same registry critical section that requests cancel.
The existing cancellation hook is delivered outside that lock.

No PID is signalled or used for authority. A stale endpoint, reused PID, new
registry, replacement document, or replacement registration cannot receive the
old request. A malformed or missing target refuses; the client never selects a
different owner after a transport failure. Ambiguous journal matches must refuse
rather than pick a different live job with the same UUID.

Save As retains the original journal/endpoint for the original job; later jobs
belong to the new journal. Close records existing truthful terminal/unknown
outcomes; it must not pretend that an issued worker is physically gone. The
physical lease retains its original endpoint until actual settlement. Endpoint
cleanup must not unlink a replacement directory/socket: cleanup owns the fresh
directory and checks pinned identities, without following journal-supplied
paths. A dead owner remains an unknown effect where the existing journal says so.

In-place JSON replacement/revert also checks the actual document-control epoch
before reusing a journal. Equal document UUID and root are insufficient: the
same registry can survive `load_project_json` while its session incarnation
changes. New jobs receive a fresh journal/nonce bound to the new epoch. Original
live jobs remain routed to their original journal and their physical leases
retain that writer lock/endpoint until actual settlement.

## Bounds and failure semantics

- At most 4 KiB per strict JSON request/reply, one newline-terminated message per
  connection, with an exact request UUID echoed in the reply.
- At most 64 live listener threads per process, one per registry, with 256 KiB
  stack, kernel backlog 8, and one sequential active connection. There is no
  per-request thread creation or unbounded application queue.
- Absolute two-second deadlines cover each nonblocking connect/write/read
  roundtrip; a CLI request performs at most two roundtrips. Existing host hooks
  execute outside the registry lock. A blocked hook can make acknowledgement
  unknown; the transport cannot forcibly terminate that physical callback.
- Validate private directory/socket ownership and modes, reject symlinks, and
  authenticate actual connected peers. A rebind cannot borrow another owner tuple.
- Acknowledgement, logical job state, authenticated original target, actual
  physical-lease presence and unknown effect are separate reply fields. Cancel
  acknowledgement does not claim staged output cleanup or physical teardown.
- A timeout/disconnect after issuance reports an unknown acknowledgement. It never
  starts/retries the effect, rewrites the journal, or fabricates a terminal event.
- A request cannot unwind the single listener. Exact-owner cancellation contains
  each observer callback while draining later events, then independently calls
  the cancel hook once. Observer failure cannot skip the hook. A throwing hook
  is never automatically retried. Ordinary in-process observer delivery keeps
  its previous unwind behavior outside this transport boundary.
- Callback unwind produces `acknowledgement_unknown`, not a confirmed receipt or
  refused mutation. Any included target/state/physical observation is labelled
  `owner_memory_snapshot` with its captured registry sequence, and omits an
  acknowledged boolean. It does not prove journal persistence or fsync durability.
  An unexpected handler unwind without proven facts carries no observation.
- Non-journaled canvas terrain renders retain the existing controller path.
- `/tmp/carto-job-<random>/cancel.sock` stays short enough for macOS Unix sockets;
  the owned directory is 0700 and socket 0600. No long `TMPDIR` or shared fixed
  socket is used. Raw/accepted descriptors are close-on-exec; macOS explicitly
  sets `SO_NOSIGPIPE`, Linux sends with `MSG_NOSIGNAL`.
- Normal endpoint Drop unlinks only the pinned owned socket/directory without
  waiting for the listener thread. Process exit/crash can leave private endpoint
  or staging artifacts, which remain unknown-effect recovery evidence.
- Endpoint creation/capacity refusal omits the header address and leaves ordinary
  jobs, staged output and owned cancellation functional. The existing
  `scripts/sandbox/confine.py` deny-network profile is unchanged. Actual confined
  socket compatibility is untested: if Unix sockets are denied, cross-process
  transport is unavailable, with no relaxation of internet denial or pipe Stop.

The constants and exact wire schema remain subject to independent source review.
File-mailbox polling would create filesystem request authority and queue/lifetime
complexity; a global service would add another registry lifetime. Neither is
proposed.

## Source test inventory — none run

`carto-cli/tests/job_cancel_owner.rs` drafts five actual CLI/owner-process cases:
pre-publication cancel/duplicate/original-key retry, committed/no-repeat output,
Save As, Close with a held worker and original `flock`, and owner exit with an
unknown outcome. They run the production staged raster exporter, held by its
actual first-strip callback. They are not simulated provider tests.

`carto-session/src/job_cancel/tests/process.rs` drafts an actual separate owner
process with two independent registries under one PID and deliberately colliding
job UUIDs. Only UUID allocation uses a private `cfg(test)` fixture input; normal
registration, controller, export, journal and physical leases run unchanged. It
also replaces an actually settled original session with an equal-document UUID
and refuses the old target. Another isolated process exhausts the real endpoint
limit and verifies successful ordinary output plus owned cancellation without an
advertised endpoint.

The unit-source cases cover explicit-host vs ordinary/model authority, exact
nonce/registration/incarnation refusal, one listener across Save As, Close/drop
with actual retained file lock and issued callback, malformed/oversized/truncated
wire data, protocol mismatch, real current-account peer credentials, CLOEXEC/
SIGPIPE handling, and symlink/replacement cleanup. A same-UID socket test does
not establish an actual different-UID denial result; that check is unperformed.

## Independent source review corrections — still unrun

Review of source checkpoint `9ae92ced` found two P2 defects. Root approved these
bounded source repairs; rereview and all runtime checks remain pending:

- Journal reuse checked only root/document identity despite same-UUID JSON reload
  rotating `agent_epoch`. It now checks the captured actual lifecycle epoch too.
  A unit-source regression and a separate-process production-export regression
  call actual `load_project_json` without replacing the registry. They keep an
  original export physically held, verify old/new journal nonce/incarnation
  separation, reject stale targets for the new job, cancel the original through
  its original address, and check actual old-writer `flock` release only after
  physical cleanup while the new worker remains live.
- An observer/hook panic could unwind the sole listener, and observer panic after
  `cancelling` could skip the hook. Requests now contain unwinds; observer and
  hook delivery are independently protected for exact-owner cancellation. Source
  regressions verify real hook counts, unknown acknowledgement with memory-only
  provenance, no hook retry or invented physical completion, journal readback
  after observer failure, and later independent cancellation on the same endpoint.

## Capability and native handoff

`cancel_job_from_local_host` is the shared explicit CLI entry and the new
`job.owner.cancel` row records it as **pending-adapter, owner #629**. The only
model parameter is the existing job UUID. Original document/incarnation/registry/
registration facts are captured and validated by the actual host client, never
invented from model arguments. The row remains unavailable through controlled
dispatch. `job.registry.cancel`, `Session::cancel_job` and FFI retain their current
same-process policy and truthful foreign-owner refusal.

#629 must implement typed native host authorization and owner-fact capture;
#326 retains the complete implemented-v1 inventory and #691 full native-agent
activation. This CLI implementation does not complete the typed agent/native
exposure gap. #50 must retain it until those integrations pass their own gates.
The pending #506 list/observe/cancel source remains independent; no chunks were
copied or a second registry/wrapper added.

## Required verification and commands — not run

Use a real separate owner test process running the production raster export and
staged publisher, held at an actual progress/publication boundary by the test's
callback. An actual `carto` child process must list and cancel it. Release the
physical callback only after checking immediate cancellation acknowledgement and
the still-owned physical lease; then assert terminal journal outcome, staged-file
cleanup and unchanged old destination. Deadlines bound hangs, not semantic timing.

Cover pre-publication cancellation, already committed/finished work, duplicate
cancel, original-key retry with no second effect, owner exit after readiness,
Save As, Close with a physically held issued callback, stale document/registry/
incarnation/registration/entry identity, colliding IDs in independent registries,
missing/forged endpoints, wrong protocol, malformed/oversized/truncated messages,
peer authentication refusal, symlink/path substitution and endpoint teardown.
Existing same-process model/capability cancellation must still refuse foreign
targets without borrowing this host-only authority.

Generate affected schemas using the coordinated runtime
window, run formatting/strict Clippy/full workspace tests, retained terrain and
resource regressions, actual two-process tests, paired app integration where
needed, independent review, and exact-current-main local CI. Update ADR 0012 and
the #497 continuation record with actual source/artifact hashes and results.
No source draft or same-process test closes #683 or #50.

After a fresh actual build, native handoff uses an owned saved package and an
existing destination: start a sufficiently large app export, then from a second
Terminal process run `carto job list <package> --json` and
`carto job cancel <package> <actual-id> --json`. Check immediate acknowledgement
separately from the later physical/terminal result and actual destination/staging
state. Repeat after Save As against the original package, after a completed
export, and around Close. Never drive the GUI while the Mac is in use. Exact
click steps, source/executable/model-free artifact hashes and actual outcomes
remain to be recorded by the coordinated native/CI owner.
# Development validation — 2026-10-15

The later [development receipt](683-development-check01.json) supersedes the
source-only status of the historical checkpoints below. Source `ecfe13f7` plus
canonical schema commit `10b6266a`, based on accepted main `b8010812`, passed
formatting, strict all-target workspace Clippy, both canonical schema checks,
the owner-control/process suite and actual CLI owner-process suite. Tested merge
`fde1f712` has tree `c49208af`. The first strict-Clippy failure and two fixture-only
style corrections are retained in the receipt.

The suites declare 16 session tests (including two fixture dispatch functions)
and six CLI tests (including one fixture dispatch function). Actual scenarios
use separate production owner/CLI processes and staged raster export callbacks;
they cover pre-publication cancellation, duplicate/no-repeat retry, completed
publication, Save As, Close with retained physical ownership, owner exit,
colliding registrations, same-UUID reload, endpoint capacity, malformed identities
and callback panics. Expected panic controls do not claim a confirmed cancellation
receipt after an unknown acknowledgement.

Kernel credential checks exercised the current account. Actual different-UID
denial, confined Unix-socket compatibility and the running-app handoff remain
unperformed. Full exact-current-main CI is still required. The host-only CLI
route does not supply the pending typed native adapter or full Chat activation
owned by #629/#691, and no model/hardware acceptance is claimed.
