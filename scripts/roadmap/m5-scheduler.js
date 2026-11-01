export const meta = {
  name: 'm5-scheduler',
  description: 'Pipelined M5 scheduler: keeps up to N slices in flight, launching each the moment its dependencies are merged and a slot of its lane type is free; each slice runs the m4-round.js loop (implement, review, fix, label)',
  phases: [
    { title: 'Schedule', detail: 'poll merged state, pick ready slices, launch per free slot' },
    { title: 'Slices', detail: 'one m4-round.js child per slice (implement, review, fix, label)' },
  ],
}

// args: { repoDir, repo, today, triage, schedule: [{number,id,title,round,lane,buildsApp,deps,parents,pointers,done}],
//         appSlots (default 2), totalSlots (default 3), maxRound (optional), pollMinutes (default 8),
//         fablePlan: [numbers], diskFloorGb (default 30), loadCeiling (default 24), memFloorPct (default 12),
//         maxLaunchesPerTick (default 2: the load average lags, so a raised slot count fills over several ticks),
//         maxRepairs (default 2, per pull request), maxConcurrentRepairs (default 1, over the slot count),
//         maxReruns (default 1: a red run on a cleanly merging pull request gets its failed jobs re-run once first),
//         controlFile (default <repoDir>/.claude/plans/m5-control.json: {totalSlots, appSlots, paused, loadCeiling},
//         read every tick so the slot counts can change without a restart) }
const MAIN = args.repoDir
const REPO = args.repo
const APP_SLOTS = args.appSlots || 2
const TOTAL_SLOTS = args.totalSlots || 3
const MAX_ROUND = args.maxRound || 999
const POLL_MIN = args.pollMinutes || 8
const FABLE_PLAN = args.fablePlan || []
const DISK_FLOOR = args.diskFloorGb || 30
let LOAD_CEILING = args.loadCeiling || 24        // 5-minute load average; 16 cores; the control file can change it
const MEM_FLOOR = args.memFloorPct || 12         // free memory, percent
const MAX_LAUNCHES = args.maxLaunchesPerTick || 2
const CONTROL = args.controlFile || `${MAIN}/.claude/plans/m5-control.json`
const WORKTREES = `${MAIN}/.claude/worktrees`   // may be a symlink to a larger volume
const ROUND_SCRIPT = `${MAIN}/scripts/roadmap/m4-round.js`

const STATE_SCHEMA = {
  type: 'object',
  properties: {
    merged: { type: 'array', items: { type: 'integer' } },
    inFlightPrs: { type: 'array', items: { type: 'object', properties: { issue: { type: 'integer' }, pr: { type: 'integer' }, state: { type: 'string' }, approved: { type: 'boolean' }, mergeable: { type: 'string' } }, required: ['issue', 'pr', 'state'] } },
    freeGb: { type: 'number' },
    load5: { type: 'number' },
    memFreePct: { type: 'number' },
    control: { type: 'object', properties: { totalSlots: { type: 'integer' }, appSlots: { type: 'integer' }, paused: { type: 'boolean' }, loadCeiling: { type: 'number' } } },
    notes: { type: 'string' },
  },
  required: ['merged', 'inFlightPrs', 'freeGb'],
}
const HINTS_SCHEMA = { type: 'object', properties: { hints: { type: 'string' }, slug: { type: 'string' } }, required: ['hints', 'slug'] }

function statePrompt(numbers) {
  return `Report the merge state of these GitHub issues of ${REPO} and the state of this Mac. Do not modify anything.
Issues: ${numbers.join(', ')}.
Run exactly these three commands and derive everything from their JSON. Never attribute a pull request to an issue by searching for '#N' in text: a colour such as '#888' or a line number in a code sample is not an issue reference.
1. 'gh issue list --repo ${REPO} --milestone "M5 Illustration and layout" --state closed --limit 200 --json number': every listed number that is in Issues is MERGED.
2. 'gh pr list --repo ${REPO} --state open --limit 100 --json number,labels,mergeable,headRefName,closingIssuesReferences': a pull request belongs to issue N exactly when closingIssuesReferences contains an entry with number N, or headRefName starts with 'issue-N-'. For each such pull request with N in Issues add {issue: N, pr: <number>, state, approved, mergeable} to inFlightPrs, where state is 'CI_FAILED' when a label is named ci-failed, else 'CONFLICT' when mergeable is CONFLICTING, else 'OPEN'; approved is true when a label is named approved; mergeable is the mergeable field as GitHub reports it (MERGEABLE, CONFLICTING or UNKNOWN).
3. 'gh pr list --repo ${REPO} --state merged --limit 60 --json number,headRefName,closingIssuesReferences': an issue in Issues with a merged pull request, by the same rule, is MERGED too.
Free disk on the volume that holds the worktrees: 'df -g ${WORKTREES} | tail -1 | awk "{print \\$4}"' (gigabytes). Load: 'sysctl -n vm.loadavg' (the second number is load5). Free memory: 'memory_pressure -Q | grep -o "[0-9]*%" | tr -d %' (memFreePct). Control file: 'cat ${CONTROL}' if it exists (JSON with totalSlots, appSlots, paused and optionally loadCeiling; return it as control, or omit control when the file is absent or invalid). Return merged (the issue numbers that are merged), inFlightPrs, freeGb, load5, memFreePct, control and a one-line notes.`
}

function hintsPrompt(slice, mergedDeps) {
  const deps = mergedDeps.map(d => `#${d.number} ${d.title} (merged${d.pr ? ', PR #' + d.pr : ''})`).join('; ') || 'none'
  return `Write the orchestrator hints for implementing GitHub issue #${slice.number} "${slice.title}" of ${REPO} (M5 slice ${slice.id}, round ${slice.round}, lane ${slice.lane}). Do not modify anything.
Read: 'gh issue view ${slice.number} --repo ${REPO} --comments' (the body is the spec; Pointers: ${slice.pointers || 'see body'}); its parent issue(s) ${slice.parents.map(p => '#' + p).join(', ')} for the full requirement text; the M5 slicing plan at ${MAIN}/.claude/plans/m5-slicing-proposal.md (sections A and the ${slice.id} body); and, for each merged dependency, its PR body and the 'Deviations' and 'Contracts' it declares: ${deps} ('gh pr view N --repo ${REPO} --json body'; find the PR with 'gh pr list --repo ${REPO} --state merged --search "Closes #N"'). Then read the actual code the slice extends in ${MAIN} (read-only; it is current origin/main): exact file paths, type names, Session methods, capability rows, FFI exports, CLI subcommands, Swift types. ALSO check for a previous attempt: if ${MAIN}/.claude/worktrees/issue-${slice.number}-* exists, run 'git -C <it> log --oneline origin/main..HEAD', 'git -C <it> status --short' and 'git ls-remote --heads origin issue-${slice.number}-*'; if there are commits, a pushed branch or uncommitted files, say so in the hints under 'RESUME NOTE' with the branch name, what the commits/files contain (read them), whether a PR exists ('gh pr list --repo ${REPO} --head <branch>'), and tell the implementer to continue from that worktree and branch (commit any WIP first, rebase onto origin/main) rather than start over, unless the work contradicts the merged contracts.
Produce 'hints' of 15-30 lines, concrete and opinionated, in the style of this example: "Build on #837 (merged as 04f677ca): carto_core::art {Page, ArtNode, ArtKind::Rect, Appearance constructors, apply_transform ADR 0015 order ...}. Deliverable: ... Tests: ... File seams: new files under X; append-only edits to Y; do not touch Z (in flight for #NNN). Humans only: ...". Name the exact contracts from the merged dependencies (type and function names, capability ids, JSON shapes), the owner decisions on #68 that apply (D-1..D-8), the lanes in flight that must not be touched (I will append them), what only a human can do, and the acceptance commands. Also produce 'slug': a kebab-case branch slug of at most 4 words. Return the object only.`
}

function roundArgs(slice, hints, slug, inFlightTitles) {
  return {
    repoDir: MAIN, repo: REPO, today: args.today, round: slice.round, milestone: 'M5 Illustration and layout',
    triage: args.triage || '731', mergeGate: 'hosted', planModel: 'opus',
    fablePlan: FABLE_PLAN.includes(slice.number) ? [slice.number] : [], reviewers: 'correctness',
    issues: [{ number: slice.number, title: slice.title, slug,
      hints: hints + `\n\nIn flight at launch (their files are off limits; keep shared edits append-only and expect a rebase): ${inFlightTitles.join('; ') || 'nothing'}.` }],
  }
}

// ---------------------------------------------------------------- run
const schedule = args.schedule.filter(s => s.round <= MAX_ROUND)
const byNumber = new Map(schedule.map(s => [s.number, s]))
const done = new Set(schedule.filter(s => s.done).map(s => s.number))
const inFlight = new Map()   // number -> { slice, promise, buildsApp }
const results = []
let tick = 0
// Slices whose loops are already running outside this scheduler (e.g. a round launched by
// hand): they occupy slots until their issue is merged, and are never launched here.
for (const n of (args.inFlightNow || [])) {
  const slice = byNumber.get(n)
  if (slice && !done.has(n)) inFlight.set(n, { slice, promise: Promise.resolve({ slice, result: null }), buildsApp: slice.buildsApp, settled: false, external: true })
}

function ready(s) { return !done.has(s.number) && !inFlight.has(s.number) && s.deps.every(d => done.has(d) || !byNumber.has(d) && d < 837) }
// How many open slices a slice transitively unblocks: the most blocking ready slice launches first,
// so the wide middle of the graph opens as early as possible. Round order breaks ties.
const dependents = new Map()
for (const s of schedule) for (const d of s.deps) { if (!dependents.has(d)) dependents.set(d, []); dependents.get(d).push(s.number) }
function blocks(n, seen = new Set()) { for (const c of dependents.get(n) || []) if (!seen.has(c)) { seen.add(c); blocks(c, seen) } return seen.size }
let totalSlots = TOTAL_SLOTS, appSlots = APP_SLOTS, paused = false
// Parked entries (finished loops awaiting merge) hold no slot. Only running loops are raced in
// the tick's wait: a parked entry's promise is resolved.
function active() { return [...inFlight.values()].filter(f => !f.awaitingMerge) }
// Implementer slots: repairs are bounded separately (MAX_CONCURRENT_REPAIRS) and do not consume them.
function slots() {
  const a = active()
  return { total: totalSlots - a.length, app: appSlots - a.filter(f => f.buildsApp).length }
}
const MAX_REPAIRS = args.maxRepairs || 2   // per pull request; then it needs a human
// A red run on a pull request that still merges cleanly is usually a timing flake on the
// loaded Mac (benchmark budgets, 10 s deadlines): re-run its failed jobs once, which costs
// nothing here, before spending a repair with full gates on it.
const MAX_RERUNS = args.maxReruns === undefined ? 1 : args.maxReruns
// Repairs unblock merges, the serial stage of the pipeline, so they never wait for an
// implementer slot or for the load ceiling (eight implementers keep load above it for hours);
// they are bounded instead: at most this many repairs build at once, over the slot count.
const MAX_CONCURRENT_REPAIRS = args.maxConcurrentRepairs || 1
function repairing() { return [...inFlight.values()].filter(f => f.repairing).length }

async function launch(slice) {
  const mergedDeps = slice.deps.filter(d => byNumber.has(d)).map(d => ({ number: d, title: byNumber.get(d).title, pr: byNumber.get(d).pr }))
  const inFlightTitles = [...inFlight.values()].map(f => `#${f.slice.number} ${f.slice.title} (lane ${f.slice.lane})`)
  const h = await agent(hintsPrompt(slice, mergedDeps), { label: `hints:#${slice.number}`, phase: 'Schedule', model: 'opus', schema: HINTS_SCHEMA })
  if (!h) { log(`#${slice.number}: no hints produced; skipping this tick`); return }
  log(`launch #${slice.number} ${slice.title} (round ${slice.round}, lane ${slice.lane}); active: ${active().length + 1}/${totalSlots}`)
  const entry = { slice, promise: null, buildsApp: slice.buildsApp, settled: false, external: false }
  entry.promise = workflow({ scriptPath: ROUND_SCRIPT }, roundArgs(slice, h.hints, h.slug, inFlightTitles))
    .then(r => ({ slice, result: Array.isArray(r) ? r[0] : r }))
    .catch(e => ({ slice, error: String(e) }))
    .finally(() => { entry.settled = true })
  inFlight.set(slice.number, entry)
}

while (done.size < schedule.length) {
  phase('Schedule')
  tick++
  // 1. refresh merged state for everything not yet done (cheap: one haiku agent)
  const pending = schedule.filter(s => !done.has(s.number)).map(s => s.number)
  const state = await agent(statePrompt(pending), { label: `state:tick-${tick}`, phase: 'Schedule', model: 'haiku', schema: STATE_SCHEMA })
  if (state) {
    for (const n of state.merged) if (byNumber.has(n) && !done.has(n)) {
      done.add(n); log(`merged #${n}`)
      if (inFlight.has(n)) { const f = inFlight.get(n); if (!f.external && !f.reported) { results.push(await f.promise); f.reported = true } inFlight.delete(n) }
      // The merged slice's worktree is only disk now. scripts/merge-queue.sh tries to remove it but
      // runs from launchd, which macOS keeps off the removable volume the worktrees live on; an
      // agent of this session has access.
      agent(`Remove the merged git worktree of issue #${n} of ${REPO}, and nothing else. Run exactly: bash -c 'cd ${MAIN} && for w in ${WORKTREES}/issue-${n}-*; do [ -d "$w" ] || continue; b=$(basename "$w"); if pgrep -qf "$b"; then echo "busy $b"; continue; fi; git worktree remove --force "$w" && git branch -D "$b" && echo "removed $b"; done; git worktree prune; echo done'. Return its output.`, { label: `cleanup:#${n}`, phase: 'Schedule', model: 'haiku' }).then(r => log(`cleanup #${n}: ${String(r).slice(0, 120)}`), e => log(`cleanup #${n} failed: ${String(e).slice(0, 120)}`))
    }
    for (const p of state.inFlightPrs) if (byNumber.has(p.issue)) byNumber.get(p.issue).pr = p.pr
  }
  // 2. collect finished children whose PR is not merged yet (review failed or blocked): keep their result, free the slot.
  //    An external slice (launched outside this scheduler) is released once its issue has an open PR
  //    (the queue finishes it) or after externalTicks ticks without one (its loop died): it is then
  //    relaunched here like any other ready slice, with fresh hints.
  const openPrIssues = new Set((state ? state.inFlightPrs : []).filter(p => ['OPEN', 'CI_FAILED', 'CONFLICT'].includes(p.state)).map(p => p.issue))
  if (state && state.control) {
    const c = state.control
    if (Number.isInteger(c.totalSlots) && c.totalSlots > 0 && c.totalSlots !== totalSlots) { log(`control: totalSlots ${totalSlots} -> ${c.totalSlots}`); totalSlots = c.totalSlots }
    if (Number.isInteger(c.appSlots) && c.appSlots > 0 && c.appSlots !== appSlots) { log(`control: appSlots ${appSlots} -> ${c.appSlots}`); appSlots = c.appSlots }
    if (typeof c.paused === 'boolean' && c.paused !== paused) { log(`control: paused ${paused} -> ${c.paused}`); paused = c.paused }
    if (typeof c.loadCeiling === 'number' && c.loadCeiling > 0 && c.loadCeiling !== LOAD_CEILING) { log(`control: loadCeiling ${LOAD_CEILING} -> ${c.loadCeiling}`); LOAD_CEILING = c.loadCeiling }
  }
  const freeGb = state ? state.freeGb : 0
  // load5 and memFreePct are optional in the schema so a failed probe cannot lose the tick's
  // merge data; a missing value is treated as unknown and does not hold launches.
  const load5 = state && typeof state.load5 === 'number' ? state.load5 : null
  const memFree = state && typeof state.memFreePct === 'number' ? state.memFreePct : null
  const hold = !state ? 'no state this tick'
    : paused ? 'paused by the control file'
    : freeGb < DISK_FLOOR ? `disk ${freeGb} GB is under the ${DISK_FLOOR} GB floor`
    : load5 !== null && load5 > LOAD_CEILING ? `load5 ${load5} is above the ${LOAD_CEILING} ceiling`
    : memFree !== null && memFree < MEM_FLOOR ? `free memory ${memFree}% is under the ${MEM_FLOOR}% floor`
    : null
  // A PR the queue refused (conflict with main, or a red CI run) gets a repair child: merge
  // main into the branch (never a rebase: a force-push is refused), rerun the gates, push,
  // clear the label. Never a second implementation. Repairs
  // obey the disk and memory floors and the pause, run at most MAX_CONCURRENT_REPAIRS at once,
  // and after MAX_REPAIRS attempts on one pull request the pull request needs a human.
  for (const p of (state ? state.inFlightPrs : [])) {
    if (!['CI_FAILED', 'CONFLICT'].includes(p.state) || !byNumber.has(p.issue)) continue
    const f = inFlight.get(p.issue)
    if (f && f.repairing) continue
    // A loop that is still running rebases in its own fix round; only a finished loop's pull
    // request needs a repair, and a conflicting one only once it is approved (the queue
    // labels ci-failed only approved pull requests, so CI_FAILED implies approved).
    if (f && !f.external && !f.settled) continue
    if (p.state === 'CONFLICT' && p.approved !== true) { log(`#${p.issue}: PR #${p.pr} conflicts with main but is not approved; its review round will rebase it`); continue }
    const attempts = (f && f.repairs) || 0
    // GitHub reports mergeability UNKNOWN for a while after main moves, which is exactly when
    // the queue has just labelled a red run; the queue only labels a red run after it saw the
    // pull request mergeable, so anything but CONFLICTING gets the cheap re-run first.
    if (p.state === 'CI_FAILED' && p.mergeable !== 'CONFLICTING' && ((f && f.reruns) || 0) < MAX_RERUNS) {
      const entry = f || { slice: byNumber.get(p.issue), promise: Promise.resolve({ slice: byNumber.get(p.issue), result: { approved: true, pr: p.pr } }), buildsApp: false, settled: true, external: false, awaitingMerge: true, reported: true }
      entry.reruns = ((f && f.reruns) || 0) + 1
      if (!f) inFlight.set(p.issue, entry)
      log(`#${p.issue}: PR #${p.pr} is CI_FAILED and not conflicting; re-running its failed jobs (rerun ${entry.reruns} of ${MAX_RERUNS}) before any repair`)
      agent(`Pull request #${p.pr} of ${REPO} is labelled ci-failed but merges cleanly, so its red run is probably a timing flake on this loaded Mac. Do exactly this and nothing else: head=$(gh pr view ${p.pr} --repo ${REPO} --json headRefOid -q .headRefOid); id=$(gh run list --repo ${REPO} --workflow ci.yml --event pull_request --commit "$head" --limit 10 --json databaseId,conclusion,status --jq '[.[] | select(.conclusion == "failure" or .conclusion == "cancelled")][0].databaseId'); if the id is empty return 'no failed run on the head' and stop; otherwise run 'gh run rerun "$id" --repo ${REPO} --failed' and, only if that command succeeded, 'gh pr edit ${p.pr} --repo ${REPO} --remove-label ci-failed' and post one PR comment 'merge-queue helper: re-ran the failed jobs of run <id> once (flake suspected); the queue re-labels ci-failed if they fail again.' Return the run id.`, { label: `rerun:#${p.issue}`, phase: 'Schedule', model: 'haiku' }).then(r => log(`#${p.issue}: rerun: ${String(r).slice(0, 120)}`), e => log(`#${p.issue}: rerun failed: ${String(e).slice(0, 120)}`))
      continue
    }
    if (attempts >= MAX_REPAIRS) { if (!(f && f.gaveUp)) { log(`#${p.issue}: PR #${p.pr} is still ${p.state} after ${attempts} repairs; needs a human`); if (f) f.gaveUp = true } continue }
    const repairHold = !state ? 'no state this tick' : paused ? 'paused by the control file'
      : freeGb < DISK_FLOOR ? `disk ${freeGb} GB is under the ${DISK_FLOOR} GB floor`
      : memFree !== null && memFree < MEM_FLOOR ? `free memory ${memFree}% is under the ${MEM_FLOOR}% floor` : null
    if (repairHold) { log(`#${p.issue}: PR #${p.pr} is ${p.state}; repair waits (${repairHold})`); continue }
    if (repairing() >= MAX_CONCURRENT_REPAIRS) { log(`#${p.issue}: PR #${p.pr} is ${p.state}; repair waits for the running repair`); continue }
    const slice = byNumber.get(p.issue)
    log(`#${p.issue}: PR #${p.pr} is ${p.state}; launching repair ${attempts + 1} of ${MAX_REPAIRS} (merge main, gates, push, clear label)`)
    const repair = agent(`Repair pull request #${p.pr} (issue #${p.issue} "${slice.title}") of ${REPO}, which the merge queue labelled ci-failed (${p.state === 'CONFLICT' ? 'it does not merge cleanly into main' : 'its CI run failed'}). Work in a temporary worktree: 'cd ${MAIN} && git fetch origin && git worktree add -B repair-${p.issue} ${WORKTREES}/repair-${p.issue} origin/$(gh pr view ${p.pr} --repo ${REPO} --json headRefName -q .headRefName) && cd ${WORKTREES}/repair-${p.issue}'. Never touch the main checkout except to read. Do NOT rebase and do NOT force-push (the permission classifier refuses force-pushes, which stranded two repairs): 'git merge -m "Merge main into #${p.issue} after the merges ahead of it" origin/main' instead (a merge commit on the pull request branch is fine; the repository merges with merge commits), resolving conflicts by keeping both sides whole and regenerating schemas/*.json with 'cargo run -p carto-core --example schemas' and 'cargo run -p carto-session --example capabilities' (never hand-merge them), then 'git add' the resolutions and 'git commit --no-edit' (add your Co-Authored-By trailer with --trailer). THEN FORM THE TRAIN: the queue merges approved pull requests oldest first, and every M5 slice adds lines to the same registration files, so each merge ahead of this one would conflict it again. List the older approved open slice pull requests that are not themselves refused, 'gh pr list --repo ${REPO} --state open --label approved --limit 100 --json number,headRefName,isDraft,labels --jq "[.[] | select(.number < ${p.pr} and (.isDraft | not) and (.headRefName | startswith(\\"issue-\\")) and ([.labels[].name] | index(\\"ci-failed\\") | not))] | sort_by(.number) | .[].headRefName"' (a ci-failed one may be genuinely red or abandoned and must never be carried; it forms its own train when its repair runs), and merge each of their heads into this branch in that order, one 'git merge -m "Merge <branch> (#<older pr>) into #${p.issue}: it merges ahead of this one" origin/<branch>' at a time, resolving conflicts the same way (keep every side's additions; regenerate the schemas; commit each merge). After that, main gaining those pull requests leaves this branch mergeable with no further repair, and the same content was reviewed on each of them. Name every merged branch in your PR comment. If CI failed, read the run: 'gh run list --repo ${REPO} --branch <branch> --limit 3 --json databaseId,conclusion' then 'gh run view <id> --repo ${REPO} --json jobs' and the ::error annotations ('gh api repos/${REPO}/check-runs/<jobId>/annotations'), and fix the cause with a test. Seed the cache first ('python3 scripts/worktree-cache.py seed "$PWD"'; cold is acceptable; it also writes a gitignored .cargo/config.toml capping cargo jobs, leave it) and copy testdata/natural-earth and testdata/downloads from ${MAIN} if absent ('cp -c -R'); 'df -h .' first (the worktrees volume) and stop with 'blocked: disk' under ${DISK_FLOOR} GB. The CPU is shared with the CI runners and eight implementers: run every build and test command under 'nice -n 10'. ${attempts === 0
  ? `Gates from engine/ (light: the hosted CI runs every gate on the pushed head, and a red run brings the pull request back for a full-gate repair; run them once, after the whole train is merged in): cargo fmt --all --check; cargo clippy --workspace --all-targets -- -D warnings; 'cargo run -p carto-core --example schemas -- --check' and 'cargo run -p carto-session --example capabilities -- --check'; and 'cargo nextest run --retries 1 -p <crate>' for every crate whose files the merge conflicts or your resolution touched. Do NOT run the workspace tests, 'make bindings', 'make app' or 'make app-test' on this attempt.`
  : `Gates from engine/ (full: the previous repair's CI run was red): cargo fmt --all --check; cargo clippy --workspace --all-targets -- -D warnings; cargo nextest run --workspace --retries 1; schemas and capabilities --check; and from the root 'make bindings && make app' (BUILD SUCCEEDED) and 'make app-test' if app/ or carto-ffi changed on either side.`} Then 'git push origin HEAD:<branch>' (a plain push: the merge commit fast-forwards the remote branch); if it is rejected as non-fast-forward, 'git fetch origin && git merge origin/<branch>' and push once more, and if that is rejected too return 'blocked: remote moved' (never force). Post a PR comment naming the conflicts/cause and what you did, and 'gh pr edit ${p.pr} --repo ${REPO} --remove-label ci-failed' (leave approved). Finally 'cd ${MAIN} && git worktree remove --force ${WORKTREES}/repair-${p.issue}'. Return the new head SHA and the gate results, or 'blocked: <reason>'.`, { label: `repair:#${p.issue}`, phase: 'Slices', model: 'opus' })
    // A repair of a pull request this run did not launch is parked as awaiting merge: the slice
    // cannot be relaunched, and the merge releases it.
    const entry = f || { slice, promise: Promise.resolve({ slice, result: { approved: true, pr: p.pr, repaired: 'repair of a pull request this run did not launch' } }), buildsApp: slice.buildsApp, settled: true, external: false, awaitingMerge: true, reported: true }
    entry.repairing = true; entry.repairs = attempts + 1
    entry.buildsApp = true   // every repair runs make app
    if (!f) inFlight.set(p.issue, entry)
    const clear = (r) => { entry.repairing = false; log(`#${p.issue}: repair ${entry.repairs} finished: ${String(r && r.message || r).slice(0, 160)}`) }
    repair.then(clear, clear)
  }
  // Park and release decisions need a successful probe: a failed one reports no open pull
  // requests, and acting on that would release every parked slice and relaunch it.
  for (const [n, f] of state ? [...inFlight] : []) {
    if (f.external) {
      f.ticks = (f.ticks || 0) + 1
      if (openPrIssues.has(n)) { f.awaitingMerge = true; continue }
      if (f.ticks > (args.externalTicks || 3) && !f.awaitingMerge) { inFlight.delete(n); log(`#${n}: external loop left no PR after ${f.ticks} ticks; slot freed, will relaunch`) }
      continue
    }
    if (!f.settled) continue
    // A finished loop whose pull request is still open stays in flight, parked as awaiting
    // merge: it holds no slot, the slice cannot be relaunched, and the merge (step 1) releases
    // it. A pull request absent for two consecutive successful ticks (closed without merging)
    // frees the slice to relaunch; one absent tick may be a partial probe.
    if (f.awaitingMerge) {
      f.absent = openPrIssues.has(n) ? 0 : (f.absent || 0) + 1
      if (f.absent >= 2 && !f.repairing) { inFlight.delete(n); log(`#${n}: its pull request has been gone for ${f.absent} ticks and the issue is not merged; will relaunch`) }
      continue
    }
    const r = await f.promise
    if (!f.reported) { results.push(r); f.reported = true }
    const outcome = r.error ? 'error: ' + r.error.slice(0, 120) : (r.result && r.result.approved ? 'approved' : 'NOT approved')
    if (openPrIssues.has(n)) { f.awaitingMerge = true; f.absent = 0; log(`#${n} finished its loop (${outcome}); PR open, parked until it merges${outcome.startsWith('NOT') ? ' (needs a human: not approved)' : ''}`); continue }
    inFlight.delete(n)
    log(`#${n} finished its loop (${outcome}) with no open pull request; slot freed, will relaunch`)
  }
  // 3. launch ready slices into free slots, most blocking first, respecting the disk, load and
  //    memory floors and the control file (slot counts and pause can change between ticks).
  const free = slots()
  if (hold) log(`${hold}; launching nothing this tick (active: ${active().length}/${totalSlots}, repairing: ${repairing()}, parked: ${inFlight.size - active().length - repairing()})`)
  else {
    const candidates = schedule.filter(ready).sort((a, b) => blocks(b.number) - blocks(a.number) || a.round - b.round || a.number - b.number)
    let total = Math.min(free.total, MAX_LAUNCHES), app = free.app
    for (const s of candidates) {
      if (total <= 0) break
      if (s.buildsApp && app <= 0) continue
      await launch(s); total--; if (s.buildsApp) app--
    }
    log(`tick ${tick}: active ${active().length}/${totalSlots} (app ${active().filter(f => f.buildsApp).length}/${appSlots}), repairing ${repairing()}, parked ${inFlight.size - active().length - repairing()}; disk ${freeGb} GB, load5 ${load5 ?? '?'}, mem free ${memFree ?? '?'}%; ready ${schedule.filter(ready).length}`)
  }
  if (done.size >= schedule.length) break
  if (active().length === 0 && schedule.filter(ready).length === 0 && !paused) {
    const blocked = schedule.filter(s => !done.has(s.number)).map(s => `#${s.number} waits for ${s.deps.filter(d => !done.has(d)).map(d => '#' + d).join(',')}`)
    log(`nothing in flight and nothing ready; waiting on merges or human steps: ${blocked.slice(0, 6).join('; ')}`)
  }
  // 4. wait for the poll interval, or for any child to finish, whichever comes first.
  //    The sleep is a real wall-clock wait; a child finishing early cuts it short.
  const children = active().filter(f => !f.external && !f.settled).map(f => f.promise)
  const sleep = agent(`Wait ${POLL_MIN} minutes for CI and the merge queue: run exactly 'sleep ${POLL_MIN * 60}' and then return the single word 'woke'.`, { label: `wait:tick-${tick}`, phase: 'Schedule', model: 'haiku' })
  await Promise.race([...children, sleep])
  if (tick > (args.maxTicks || 400)) { log('tick limit reached; stopping the scheduler (resume to continue)'); break }
}
return { done: [...done], results: results.map(r => ({ issue: r.slice.number, approved: !!(r.result && r.result.approved), pr: r.result && r.result.pr, error: r.error })) }
