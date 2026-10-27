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
//         fablePlan: [numbers], diskFloorGb (default 30) }
const MAIN = args.repoDir
const REPO = args.repo
const APP_SLOTS = args.appSlots || 2
const TOTAL_SLOTS = args.totalSlots || 3
const MAX_ROUND = args.maxRound || 999
const POLL_MIN = args.pollMinutes || 8
const FABLE_PLAN = args.fablePlan || []
const DISK_FLOOR = args.diskFloorGb || 30
const ROUND_SCRIPT = `${MAIN}/scripts/roadmap/m4-round.js`

const STATE_SCHEMA = {
  type: 'object',
  properties: {
    merged: { type: 'array', items: { type: 'integer' } },
    inFlightPrs: { type: 'array', items: { type: 'object', properties: { issue: { type: 'integer' }, pr: { type: 'integer' }, state: { type: 'string' } }, required: ['issue', 'pr', 'state'] } },
    freeGb: { type: 'number' },
    notes: { type: 'string' },
  },
  required: ['merged', 'inFlightPrs', 'freeGb'],
}
const HINTS_SCHEMA = { type: 'object', properties: { hints: { type: 'string' }, slug: { type: 'string' } }, required: ['hints', 'slug'] }

function statePrompt(numbers) {
  return `Report the merge state of these GitHub issues of ${REPO} and the free disk on this Mac. Do not modify anything.
Issues: ${numbers.join(', ')}.
For each: run 'gh issue view N --repo ${REPO} --json state,closedAt' and, if open, 'gh pr list --repo ${REPO} --search "Closes #N in:body" --state all --json number,state,mergedAt --limit 5' (also try --head issue-N-); an issue is MERGED when it is closed OR a PR that closes it has state MERGED. List every open PR that references one of these issues under inFlightPrs with its state (OPEN/MERGED/CLOSED).
Free disk: 'df -g / | tail -1 | awk "{print \\$4}"' (gigabytes). Return merged (the issue numbers that are merged), inFlightPrs, freeGb, and a one-line notes.`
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
function slots() {
  const app = [...inFlight.values()].filter(f => f.buildsApp).length
  return { total: TOTAL_SLOTS - inFlight.size, app: APP_SLOTS - app }
}

async function launch(slice) {
  const mergedDeps = slice.deps.filter(d => byNumber.has(d)).map(d => ({ number: d, title: byNumber.get(d).title, pr: byNumber.get(d).pr }))
  const inFlightTitles = [...inFlight.values()].map(f => `#${f.slice.number} ${f.slice.title} (lane ${f.slice.lane})`)
  const h = await agent(hintsPrompt(slice, mergedDeps), { label: `hints:#${slice.number}`, phase: 'Schedule', model: 'opus', schema: HINTS_SCHEMA })
  if (!h) { log(`#${slice.number}: no hints produced; skipping this tick`); return }
  log(`launch #${slice.number} ${slice.title} (round ${slice.round}, lane ${slice.lane}); in flight: ${inFlight.size + 1}`)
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
    for (const n of state.merged) if (byNumber.has(n) && !done.has(n)) { done.add(n); log(`merged #${n}`); if (inFlight.has(n)) { const f = inFlight.get(n); if (!f.external) results.push(await f.promise); inFlight.delete(n) } }
    for (const p of state.inFlightPrs) if (byNumber.has(p.issue)) byNumber.get(p.issue).pr = p.pr
  }
  // 2. collect finished children whose PR is not merged yet (review failed or blocked): keep their result, free the slot.
  //    An external slice (launched outside this scheduler) is released once its issue has an open PR
  //    (the queue finishes it) or after externalTicks ticks without one (its loop died): it is then
  //    relaunched here like any other ready slice, with fresh hints.
  const openPrIssues = new Set((state ? state.inFlightPrs : []).filter(p => p.state === 'OPEN').map(p => p.issue))
  for (const [n, f] of [...inFlight]) {
    if (f.external) {
      f.ticks = (f.ticks || 0) + 1
      if (openPrIssues.has(n)) { f.awaitingMerge = true; continue }
      if (f.ticks > (args.externalTicks || 3) && !f.awaitingMerge) { inFlight.delete(n); log(`#${n}: external loop left no PR after ${f.ticks} ticks; slot freed, will relaunch`) }
      continue
    }
    if (!f.settled) continue
    const r = f.external ? { slice: f.slice, result: null } : await f.promise
    results.push(r); inFlight.delete(n)
    log(`#${n} finished its loop (${r.error ? 'error: ' + r.error.slice(0, 120) : (r.result && r.result.approved ? 'approved, awaiting merge' : 'not approved or external')}); slot freed`)
  }
  // 3. launch ready slices into free slots, in round order, respecting the disk floor
  const free = slots()
  const freeGb = state ? state.freeGb : 0
  if (freeGb < DISK_FLOOR) log(`disk ${freeGb} GB is under the ${DISK_FLOOR} GB floor; launching nothing this tick`)
  else {
    const candidates = schedule.filter(ready).sort((a, b) => a.round - b.round || a.number - b.number)
    let total = free.total, app = free.app
    for (const s of candidates) {
      if (total <= 0) break
      if (s.buildsApp && app <= 0) continue
      await launch(s); total--; if (s.buildsApp) app--
    }
  }
  if (done.size >= schedule.length) break
  if (inFlight.size === 0 && schedule.filter(ready).length === 0) {
    const blocked = schedule.filter(s => !done.has(s.number)).map(s => `#${s.number} waits for ${s.deps.filter(d => !done.has(d)).map(d => '#' + d).join(',')}`)
    log(`nothing in flight and nothing ready; waiting on merges or human steps: ${blocked.slice(0, 6).join('; ')}`)
  }
  // 4. wait for the poll interval, or for any child to finish, whichever comes first.
  //    The sleep is a real wall-clock wait; a child finishing early cuts it short.
  const children = [...inFlight.values()].filter(f => !f.external).map(f => f.promise)
  const sleep = agent(`Wait ${POLL_MIN} minutes for CI and the merge queue: run exactly 'sleep ${POLL_MIN * 60}' and then return the single word 'woke'.`, { label: `wait:tick-${tick}`, phase: 'Schedule', model: 'haiku' })
  await Promise.race([...children, sleep])
  if (tick > (args.maxTicks || 400)) { log('tick limit reached; stopping the scheduler (resume to continue)'); break }
}
return { done: [...done], results: results.map(r => ({ issue: r.slice.number, approved: !!(r.result && r.result.approved), pr: r.result && r.result.pr, error: r.error })) }
