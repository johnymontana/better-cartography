export const meta = {
  name: 'm4-round',
  description: 'One round of the roadmap loop: implement each issue in a persistent worktree (self-reviewed) and open a PR, review on disk, fix in the same worktree, delta-review, label approved; self-hosted CI and the merge queue do the rest',
  phases: [
    { title: 'Plan', detail: 'only for contract-defining issues named in fablePlan (Fable); everyone else implements straight from the hints' },
    { title: 'Implement', detail: 'one Opus agent per issue in a persistent worktree it keeps for the fix rounds; self-reviews, then opens a PR', model: 'opus' },
    { title: 'Review', detail: 'one correctness reviewer per PR reading the worktree on disk; delta reviews after round one' },
    { title: 'Fix', detail: 'must-fix findings fixed in the same worktree (warm build cache), then delta re-review', model: 'opus' },
  ],
}

const MAIN = args.repoDir
const REPO = args.repo
const TODAY = args.today
const ISSUES = args.issues // 'auto' | [{number, hints}]
const ROUND = args.round
const MILESTONE = args.milestone || 'M4 Data acquisition'
const TRIAGE = args.triage || '731'
const PLAN_MODEL = args.planModel || 'opus'
const FABLE_PLAN = args.fablePlan || [] // issue numbers whose planner runs on Fable (contract-defining issues)
const MERGE_GATE = args.mergeGate || 'hosted' // 'hosted' (the script labels approved; self-hosted CI + merge queue) | 'local' (scripts/local-ci.sh by the orchestrator)
const MAX_REVIEW_ROUNDS = args.maxReviewRounds || 2
const WORKTREES = `${MAIN}/.claude/worktrees`
function worktreeFor(number, slug) { return `${WORKTREES}/issue-${number}-${slug}` }

const PICK_SCHEMA = {
  type: 'object',
  properties: {
    issues: { type: 'array', items: { type: 'object', properties: {
      number: { type: 'integer' }, title: { type: 'string' }, hints: { type: 'string' } },
      required: ['number', 'title', 'hints'] } },
    notes: { type: 'string' },
  },
  required: ['issues', 'notes'],
}
function pickPrompt(max) {
  return `You are the planner choosing the next batch of GitHub issues for round ${ROUND} of the M4 Data acquisition loop of Better Cartography (${REPO}). Do not implement anything and do not modify files anywhere.

Since 2026-10-24 the owner scopes M4 to hardening the existing sources, the catalog planning experience and the assistant: new data-source adapters (#355, #356, #357, anything in milestone 'M8 - Catalog v2' or 'Post-1.0') are deferred and must never be picked. An issue is READY when all of these hold: open; in milestone '${MILESTONE}'; not labelled in-progress, blocked or type:epic (needs-human marks an owner step inside the issue, not an exclusion; defer that step explicitly); every issue listed under its '## Depends on' section is closed, or is open but labelled 'blocked' (treat '- None' as no dependency); and no open pull request references it (check 'gh pr list --repo ${REPO} --state open --json number,title,body,closingIssuesReferences'). Pick at most ${max} ready issues, preferring: (1) issues that unblock the most others (count how many open M4 issues list them under Depends on), (2) a mix of lanes so parallel implementers do not touch the same files (engine: carto-catalog, carto-data, carto-testkit, carto-session capabilities and jobs; Swift: app/Sources, app/Packages; CLI: carto-cli), (3) small fixes.

Procedure: 'gh issue list --repo ${REPO} --milestone "${MILESTONE}" --state open --limit 100 --json number,title,labels,body' and the same with --state closed --limit 200 to resolve dependencies; read each candidate with 'gh issue view N --repo ${REPO} --comments'; read ${MAIN}/AGENTS.md (process rules of 2026-10-16), ${MAIN}/docs/design/reviews/701-catalog-review.md (the M4 design, acceptance ids CAT-01..CAT-07) and the epic 'gh issue view 58 --repo ${REPO}' (slices A/B/C) to know what is already merged and which contracts exist.

For each chosen issue write 'hints' (8–20 lines) for its implementation planner: what already exists on main that it must build on (file paths, type names), the design decisions from the catalog review it must follow, which other issues in this batch touch nearby files and how to stay append-only, and what only a human can do (so it is deferred, not faked). Record in 'notes' which ready issues you left out and why, and which open issues are blocked only by human gates.`
}

const PLAN_SCHEMA = {
  type: 'object',
  properties: {
    number: { type: 'integer' }, title: { type: 'string' }, slug: { type: 'string' },
    guidance: { type: 'string' }, contracts: { type: 'string' }, risks: { type: 'string' },
  },
  required: ['number', 'title', 'slug', 'guidance'],
}
const IMPL_SCHEMA = {
  type: 'object',
  properties: {
    issue: { type: 'integer' }, status: { type: 'string', enum: ['pr_open', 'blocked'] },
    pr: { type: 'integer' }, branch: { type: 'string' }, summary: { type: 'string' },
    verification: { type: 'string' }, deferred: { type: 'array', items: { type: 'string' } },
    decisions: { type: 'string' }, triage_notes: { type: 'array', items: { type: 'string' } },
    native_check: { type: 'string' },
  },
  required: ['issue', 'status', 'summary', 'verification'],
}
const REVIEW_SCHEMA = {
  type: 'object',
  properties: {
    verdict: { type: 'string', enum: ['approve', 'changes_requested'] },
    findings: { type: 'array', items: { type: 'object', properties: {
      severity: { type: 'string', enum: ['must_fix', 'should_fix', 'nit'] },
      file: { type: 'string' }, summary: { type: 'string' }, detail: { type: 'string' } },
      required: ['severity', 'summary', 'detail'] } },
    acceptance: { type: 'string' },
  },
  required: ['verdict', 'findings', 'acceptance'],
}

const READING = `Read, in this order: 'gh issue view N --repo ${REPO} --comments' for the issue (Context, Depends on, Tasks, Acceptance; a dated Amendments section overrides older wording); ${MAIN}/AGENTS.md (the process rules of 2026-10-16 override everything else: no per-issue evidence documents, no filing issues from a branch, one correctness review per PR, issues are user-visible slices); ${MAIN}/PLAN.md §3.1 'Data acquisition and management' and §4.10 'Data acquisition'; ${MAIN}/docs/design/reviews/701-catalog-review.md (the M4 design: CAT-01..CAT-07 acceptance ids, the state matrix, the recommended defaults in 'Decisions and review evidence'); the epic 'gh issue view 58 --repo ${REPO}' (slices and acceptance); ${MAIN}/docs/adr/0012-capability-registry-and-operation-contract.md (every new capability is a manifest row with schema, prerequisites, policy and conformance coverage); ${MAIN}/docs/m3-readiness-review.md §3 for the architecture decisions M4 builds on (Rust-owned capability registry under engine/crates/carto-session/src/capabilities/, the job registry in carto-session/src/jobs.rs and job_journal.rs, prepared commits in prepared_data.rs, host context and external-effect staging). For user-facing work also read ${MAIN}/design/native-v0.2/README.md, ${MAIN}/docs/design/reviews/698-native-adoption-plan.md and the boards the issue cites (design/native-v0.2/boards/04-catalog.jpg, 05-catalog-fetch.jpg, 06-imported-layers.jpg, 14-catalog-elevation.jpg, 15-catalog-connect.jpg, 16-source-refresh.jpg, 17-catalog-project-folder.jpg; open them with the Read tool). Then read the actual code under the issue's Pointers in ${MAIN} (read-only) so your output matches what exists today: exact files, functions, structs, Session methods, capability rows, FFI exports, CLI subcommands, Swift types.`

const ENV = `
## Environment and ground rules
- Repository: ${REPO} (private; gh is authenticated as the owner; git pushes work over HTTPS). Main checkout: ${MAIN}, branch main. You work in ONE persistent git worktree for this issue, WT (its path is given below); create it if it does not exist ('git -C ${MAIN} fetch origin && git -C ${MAIN} worktree add -B <branch> "$WT" origin/main') and 'cd "$WT"' before anything else. Never edit, build in, check out or commit in the main checkout; reading its files is fine. The worktree is kept between the implementation and fix rounds so its build cache stays warm: do NOT delete engine/target or app/build when you finish; the orchestrator removes the worktree after the PR merges.
- Machine: Apple silicon M3 Max, 16 cores, 64 GB, macOS 27, Xcode 27, Rust per rust-toolchain.toml, Homebrew GDAL/PROJ/GEOS, xcodegen. The worktrees live on a large volume shared with several other implementers, each of whose full build writes about 35 GB: run 'df -h .' from your worktree (not 'df -h /', which is the internal disk) before the first build and again before 'make app', and stop with status 'blocked' (reason 'disk') if under 30 GB are free. CPU is shared with the CI runners and up to seven other implementers, and the CI runners must win: run EVERY build and test command under 'nice -n 10' ('nice -n 10 cargo clippy ...', 'nice -n 10 cargo test ...', 'nice -n 10 make bindings', 'nice -n 10 make app', 'nice -n 10 make app-test'); the seed step writes .cargo/config.toml in your worktree capping cargo at 6 jobs (gitignored: never commit, edit or delete it, never pass '-j'); do not run two builds at once in your worktree. Never run 'cargo clean'.
- Build cache. An immutable snapshot is published at ${MAIN}/.claude/cache/worktree-build/current/{engine/target,app/build}. Before the first cargo or xcodebuild command, from your worktree root run 'python3 scripts/worktree-cache.py seed "$PWD"' (APFS-clones the snapshot; the helper explains the cold fallback if no snapshot exists) and '[ -e testdata/natural-earth ] || cp -c -R ${MAIN}/testdata/natural-earth testdata/natural-earth' and '[ -e testdata/downloads ] || cp -c -R ${MAIN}/testdata/downloads testdata/downloads' (the Tetons sample that 'make app' prepares; without it the app build stops before xcodebuild). Do not copy a live build directory and do not share a Cargo target between worktrees.
- Networking: the engine tests and every default test you add must pass with networking denied and must make no request; the build itself may need the network only for crates.io (prefer no new dependencies; if the issue truly needs an HTTP client or a local test server, use what Cargo.lock already has — 'ureq' is present — or a tiny std-only implementation, and name the choice in 'decisions'). Never contact a real provider from a test. Local inference only; no cloud provider, no network fallback.
- Quality gates, all mandatory before pushing, from engine/: 'cargo fmt --all --check', 'cargo clippy --workspace --all-targets -- -D warnings', 'cargo test --workspace', and 'cargo run -p carto-core --example schemas -- --check' when a carto-core type or schema changed (run 'make schemas' to regenerate). If you changed a capability manifest row, regenerate schemas/capabilities.json the way the existing tests expect and run the capability conformance tests. If you changed anything under app/ or engine/crates/carto-ffi, also run from the repo root 'make bindings' then 'make app' and confirm 'BUILD SUCCEEDED' (xcodebuild output is filtered and 'make app' always exits 0, so grep for that line), then 'make app-test'. If the Swift build reports undefined engine symbols right after 'make bindings', run 'make bindings && make app' once more.
- CLI smoke for engine changes, from engine/ (unique NAME): 'cargo run -p carto-cli -- new /tmp/NAME.bcarto --name Demo --crs EPSG:8857', 'add' ../testdata/natural-earth/ne_110m_admin_0_countries.geojson, 'render /tmp/NAME.bcarto --out /tmp/NAME.png', 'export /tmp/NAME.bcarto -o /tmp/NAME.svg'; plus the new 'carto catalog ...' subcommands when your issue adds them. Look at the PNG with the Read tool.
- Do not run scripts/local-ci.sh, never merge a PR, never push to main, never add the 'approved' label yourself. ${MERGE_GATE === 'local' ? 'The orchestrator runs scripts/local-ci.sh serially and merges.' : 'The orchestrator labels approved PRs; CI runs on the owner\'s self-hosted runners and scripts/merge-queue.sh merges when it is green.'}
- Git conventions: imperative subject, body explains why, 'Closes #N' for the issue; end every commit message with the Co-Authored-By trailer your attribution rule specifies. PR bodies end with '🤖 Generated with [Claude Code](https://claude.com/claude-code)'.
- Shared files: never edit CHANGELOG.md, docs/m3-status.md or docs/m3.1-status.md on your branch. Put your changelog entry in a new file changelog.d/<issue>-<slug>.md (one or two lines, ending with the issue reference). Do not write a per-issue evidence document under docs/: the PR body carries what shipped, the exact verification commands and results, the app click path and the deferred items (AGENTS.md process rules). A short design note is allowed only when the issue asks for an ADR or a guide. If an existing file your issue must change is also changed by another in-flight issue (the risks section names them), keep your edits append-only and in your own module files where possible.
- Keep GitHub truthful: when you start, add the label in-progress ('gh issue edit N --repo ${REPO} --add-label in-progress') and comment on the issue with the branch name and what you are about to do; when you open the PR, tick completed '- [ ]' tasks in the issue body and comment with the PR link, verification and deferred items. If you discover a bug or gap outside your issue, fix it in your PR when that takes under half an hour; otherwise post one comment on the triage issue #${TRIAGE} ('<area> — <one sentence> — PR #N — <file:line>') and list it in 'triage_notes'. Never file a new issue (AGENTS.md process rules).
- Disk: the worktree's build output stays for the next round. Do not run 'cargo clean'. If 'df -h .' (from your worktree) shows under 30 GB free at any point, stop with status 'blocked' (reason 'disk').
`

function planPrompt(item) {
  return `You are the planner for GitHub issue #${item.number} of Better Cartography (${REPO}), round ${ROUND} of the M4 Data acquisition loop. Write code-level implementation guidance for an Opus implementer. Do not implement anything and do not modify files anywhere.

${READING.replace('N --repo', `${item.number} --repo`)}

Orchestrator hints for this issue:
${item.hints}

Produce:
- slug: kebab-case branch slug, at most 4 words.
- guidance: 20-60 lines, concrete and opinionated: the crate/module/file layout to create, the public types and function signatures (Rust and, where relevant, Swift) with their names, what existing code to extend and how (name the functions), the capability manifest rows to add (ids, prerequisites, policy), the tests to write and where, how to verify headlessly (commands), what to leave out, and the order of work. Where the catalog review and the epic fixed a decision (descriptors ship with the app and search works offline; licence 'check' blocks Add; AOI frozen at plan time with explicit CRS and axis order; requested versus delivered detail stay distinct; unknown estimates stay unknown with a reason; credentials are opaque references; no document transaction spans network work; one Undo step per add), repeat the decision explicitly so the implementer cannot drift.
- contracts: the exact public interface other in-flight and later M4 issues will build on (type names, function signatures, JSON shapes, capability ids and argument schemas, stage names, event payloads), so parallel implementers converge. Be precise; this text is handed to them verbatim.
- risks: merge-conflict hotspots with the other round-${ROUND} issues and how to keep additions append-only; anything only a human, real credentials or a real provider can do (so the implementer defers it explicitly rather than faking it).

Return the object only.`
}

function implementPrompt(item, plan, contracts) {
  return `Implement GitHub issue #${item.number} ("${plan.title}") of Better Cartography (${REPO}), a Mac-native cartography app with a Rust engine and a Swift app. Finish the whole issue: every Task and every Acceptance bullet, except what a headless coding agent cannot do (real provider or credential smoke, owner decisions, cartographer review, GUI screenshots while the Mac is in use): defer those explicitly in 'deferred', never fake them with mocks presented as evidence.

${READING.replace('N --repo', `${item.number} --repo`)} If the issue changes what a user sees in the app, port presentation from the matching concept views under design/native-v0.2/Sources/ (never the concept's planner or analysis logic) and in the PR body name the board, list deviations, and attach an app screenshot or say why it cannot be captured headlessly and give the exact click path. Follow AGENTS.md exactly: one behaviour in one place (engine logic in carto-session or the crates below it, exposed through carto-ffi for the app and carto-cli for the CLI); every project mutation is a Command with apply/revert; rendering only from the display-list IR; style properties are constants or SQL; Swift 6 strict concurrency, main-actor UI, nonisolated document read/write paths, no force-unwraps outside loadView; unit tests next to the code; local inference only.

Planner guidance:
${plan.guidance}

Contracts shared with the other issues in this round (follow them verbatim; if you must deviate, say exactly how in 'decisions' and comment on the issue):
${contracts}

Known risks and conflict hotspots:
${plan.risks || 'none recorded'}

Orchestrator hints:
${item.hints}
${ENV}

Your worktree: WT=${worktreeFor(item.number, plan.slug)} (branch issue-${item.number}-${plan.slug}).

## Steps
1. Setup as above (create WT from origin/main, cd into it, seed the build cache). Comment on the issue that work started on that branch.
2. Implement with tests. Keep the diff focused on the issue; refactor only where the issue needs it.
3. Run every quality gate and the smoke test; fix everything they report. Verify each Acceptance bullet as far as you can headlessly (run the CLI, run the engine tests with networking denied, render PNGs and look at them). Record exactly what you ran.
3b. Self-review before opening the PR: read your whole diff ('git diff origin/main...HEAD') with the correctness lens a reviewer will apply (logic errors; undo/redo symmetry of new Commands; error paths leaving a project, job or transaction in a bad state; cancellation that can still commit late; FFI/threading; Swift 6 strict concurrency; any test or default path reaching the network; secrets in plans, logs, project files or model context; fabricated estimates or completeness; regressions in existing behaviour; tests that merely compile), AND the contract lens (every shared contract and every decision the hints or plan fixed, declared explicitly in the PR body under 'Deviations' when you deviate). Fix what you find, rerun the affected gates, and list in 'verification' what the self-review changed. A PR body that silently deviates from a contract costs a full review round.
4. Commit in meaningful commits and push: 'git push -u origin issue-${item.number}-${plan.slug}'.
5. Open the PR: 'gh pr create --repo ${REPO} --base main --head issue-${item.number}-${plan.slug} --title "<imperative subject>" --body-file <file>'. Body: what changed and why (by area), how it was verified (commands and results), what is deferred and why, the exact click path if the app changed, 'Closes #${item.number}', then the generated-with footer. Add the changelog fragment (not CHANGELOG.md).
6. Update the issue: tick completed tasks in the body ('gh issue view ${item.number} --repo ${REPO} --json body -q .body', edit, 'gh issue edit ${item.number} --repo ${REPO} --body-file <file>') and comment with the PR link, what was done, verification and deferred items. Do not close the issue; the merge closes it.
7. Leave the worktree and its build output in place.

Return: issue; status ('pr_open' when the PR exists and all gates passed, else 'blocked' with the reason in summary); pr; branch; summary (what changed by file area, 5-15 lines); verification (commands and results); deferred; decisions (anything that changes PLAN.md, an ADR or a shared contract, else 'none'); triage_notes (one line per triage comment you posted); native_check (the exact steps a person should run in the built app, or 'none').`
}

const LENSES = [
  { key: 'correctness', model: 'opus', focus: 'Your lens is correctness and robustness: logic errors; undo/redo symmetry of new Commands; error paths that leave the project, a job or a transaction in a bad state (no History transaction may stay open across a network wait); cancellation that can still commit late; FFI and threading (Engine is Sendable); Swift 6 strict-concurrency violations; any test or default code path that reaches the network or a real provider (must_fix); secrets in plans, logs, project files or model context (must_fix); estimates or completeness fabricated where the design says unknown or partial; regressions in existing behaviour (render_png and SVG output, goldens, CLI commands, package save/load, terrain, the capability manifest and its conformance tests); and whether the tests exercise the new behaviour or merely compile.' },
  { key: 'acceptance', model: 'sonnet', focus: 'Your lens is acceptance and conventions: go through every Task and every Acceptance bullet of the issue and state for each whether the diff satisfies it (cite file and function) or not; check AGENTS.md conventions (engine logic in carto-session or below, exposed in both carto-ffi and carto-cli; mutations as Commands; no engine logic in Swift; rendering only from the display list); check that the shared contracts named in the PR were followed; check that the PR description, changelog fragment and issue comment are accurate about what was verified and what was deferred, and that nothing mocked is presented as qualification evidence.' },
]

function reviewPrompt(item, plan, impl, lens, contracts, attempt, previousFindings) {
  const wt = worktreeFor(item.number, plan.slug)
  const delta = attempt > 1 ? `This is review round ${attempt}: a DELTA review. Round ${attempt - 1} found these items, which a fix agent says it addressed:
${(previousFindings || []).map((f, i) => `${i + 1}. [${f.severity}] ${f.file || ''}: ${f.summary}`).join('\n')}
Check only (a) that each must_fix is actually resolved (read the fix commits: 'git -C ${wt} log --oneline origin/main..HEAD' and 'git -C ${wt} show <sha>'), (b) the files those commits touched, for new defects the fix introduced, and (c) nothing else. Do not re-review unchanged files. A should_fix or nit the fix agent chose not to do is not a must_fix.` : ''
  return `Review pull request #${impl.pr} (branch ${impl.branch}) of ${REPO}, which implements issue #${item.number} ("${plan.title}"). ${lens.focus}
${delta}
How to look: the PR branch is checked out at ${wt} (a git worktree of the main checkout; read it on disk, which is far faster than the GitHub API; do not modify it, do not check anything out, do not run cargo or xcodebuild there since a build may be in progress; 'git -C ${wt} diff origin/main...HEAD' is the whole diff). 'gh pr view ${impl.pr} --repo ${REPO} --comments' for the PR body and prior review comments; 'gh issue view ${item.number} --repo ${REPO} --comments' for the spec; ${MAIN}/docs/design/reviews/701-catalog-review.md for the M4 design decisions and ${MAIN}/docs/adr/0012-capability-registry-and-operation-contract.md for the capability contract. Base versions are the files in ${MAIN} (read-only). You may run a single focused test from a COPY if a finding depends on it ('cargo test -p <crate> <name>' from ${wt}/engine is allowed only if 'pgrep -f "cargo|xcodebuild"' shows no build running in that worktree). The PR description is a claim to check, not evidence.

Shared contracts the PR must follow:
${contracts}

Severity: 'must_fix' = a bug, a convention AGENTS.md forbids, an UNDECLARED contract deviation (a deviation the PR body declares under 'Deviations' with a reason is not a must_fix; say in 'acceptance' whether you agree with it), a missing acceptance item the agent could have done, or a test that does not test; 'should_fix' = worth doing now but not blocking; 'nit' = style. A PR-body or changelog wording problem alone is at most should_fix. Needing a rebase is not a must_fix. Be specific: file, function, what is wrong, what would fix it. Do not pad. Verdict 'approve' when there is no must_fix finding. If you find a real defect outside the PR's scope, post one comment on the triage issue #${TRIAGE} ('<area> — <one sentence> — PR #N — <file:line>') and mention it in 'acceptance'. Never file an issue (AGENTS.md process rules).

User-facing UI: if the PR changes what a user sees in the app, it must name the native concept board it implements (design/native-v0.2/boards/) and include an app screenshot or, when it cannot be captured headlessly, the exact click path (AGENTS.md process rules). A missing board citation is a must_fix.

Return: verdict; findings; acceptance (one line per Task and Acceptance bullet: met / not met / cannot verify headlessly, with evidence).`
}

function fixPrompt(item, plan, impl, findings, attempt, contracts) {
  const list = findings.map((f, i) => `${i + 1}. [${f.severity}] ${f.file || ''}: ${f.summary}\n   ${f.detail}`).join('\n')
  return `Address review findings on pull request #${impl.pr} (branch ${impl.branch}) of ${REPO}, which implements issue #${item.number} ("${plan.title}"). Fix attempt ${attempt}.

Findings (every must_fix is mandatory; do should_fix items when cheap):
${list}

Shared contracts:
${contracts}
${ENV}

Your worktree: WT=${worktreeFor(item.number, plan.slug)}; it already holds branch ${impl.branch} with a warm build cache from the implementation round. Steps: 'cd "$WT" && git fetch origin && git status' (must be clean; if origin/main moved, 'git rebase origin/main' first); read the findings, the issue and the PR diff; make the fixes with tests; run the gates that the changed files need (fmt, clippy and the tests of the touched crates always; the full workspace tests when a shared crate changed; the app build only if app/ or carto-ffi changed); commit (say which findings each commit addresses); 'git push --force-with-lease origin HEAD:${impl.branch}'; post a PR comment listing each finding and what you did, including any you disagree with and why (with evidence); also fix any should_fix that is a one-line PR-body or changelog correction; update issue checkboxes if more tasks completed; leave the worktree in place.

Return: issue; status ('pr_open' if pushed and gates pass, else 'blocked'); pr; branch (the PR branch); summary; verification; deferred; decisions; triage_notes; native_check.`
}

// ---------------------------------------------------------------- run
phase('Plan')
let ISSUE_LIST = ISSUES
if (ISSUES === 'auto') {
  const picked = await agent(pickPrompt(args.batch || 4), { label: `pick:round-${ROUND}`, phase: 'Plan', model: 'fable', schema: PICK_SCHEMA })
  if (!picked || !picked.issues || picked.issues.length === 0) {
    log(`Round ${ROUND}: nothing ready. ${picked ? picked.notes : 'picker returned nothing'}`)
    return { picked, results: [] }
  }
  log(`Round ${ROUND}: picked ${picked.issues.map(i => '#' + i.number + ' ' + i.title).join('; ')}. ${picked.notes}`)
  ISSUE_LIST = picked.issues
}
function slugOf(title) { return title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').split('-').slice(0, 4).join('-') }
const plans = (await parallel(ISSUE_LIST.map(item => () =>
  FABLE_PLAN.includes(item.number)
    ? agent(planPrompt(item), { label: `plan:#${item.number}`, phase: 'Plan', model: 'fable', schema: PLAN_SCHEMA })
    : Promise.resolve({ number: item.number, title: item.title, slug: item.slug || slugOf(item.title), guidance: 'No separate planner this round: the orchestrator hints below are the plan. Read the code under the issue Pointers first and decide the layout yourself; name your decisions in the PR body.', contracts: item.contracts || '', risks: item.risks || '' })))).filter(Boolean)
const contracts = plans.map(p => `### #${p.number} ${p.title}\n${p.contracts || '(none)'}`).join('\n\n')
log(`Round ${ROUND}: planned ${plans.map(p => '#' + p.number).join(', ')}`)

const results = await pipeline(plans,
  (plan) => {
    const item = ISSUE_LIST.find(i => i.number === plan.number)
    return agent(implementPrompt(item, plan, contracts), { label: `implement:#${plan.number}`, phase: 'Implement', model: 'opus', schema: IMPL_SCHEMA })
      .then(impl => ({ item, plan, impl }))
  },
  async (r) => {
    const { item, plan } = r
    let current = r.impl
    // An implementer that pushed a PR and then stopped at the disk floor before the app
    // build still gets reviewed: the review reads the worktree, and the hosted App job
    // builds the Swift side. Only a missing PR skips the review.
    if (!current || !current.pr) {
      log(`#${item.number}: no PR (${current ? current.status + ': ' + String(current.summary).slice(0, 200) : 'agent returned nothing'})`)
      return { ...r, approved: false, findings: [] }
    }
    if (current.status !== 'pr_open') log(`#${item.number}: PR #${current.pr} is open but the implementer reported '${current.status}' (${String(current.summary).slice(0, 160)}); reviewing anyway`)
    let findings = [], acceptance = '', previous = []
    for (let attempt = 1; attempt <= MAX_REVIEW_ROUNDS + 1; attempt++) {
      const reviews = (await parallel(LENSES.filter(lens => args.reviewers === 'both' || lens.key === 'correctness').map(lens => () =>
        agent(reviewPrompt(item, plan, current, lens, contracts, attempt, previous), { label: `review:#${item.number}:${lens.key}:${attempt}`, phase: 'Review', model: lens.model, schema: REVIEW_SCHEMA })))).filter(Boolean)
      findings = reviews.flatMap(x => x.findings || [])
      acceptance = reviews.map(x => x.acceptance).join('\n')
      const mustFix = findings.filter(f => f.severity === 'must_fix')
      if (mustFix.length === 0) {
        log(`#${item.number}: approved after review round ${attempt} (${findings.length} non-blocking findings)`)
        if (MERGE_GATE === 'hosted') {
          const labelled = await agent(`Add the 'approved' label to pull request #${current.pr} of ${REPO}: run exactly 'gh pr edit ${current.pr} --repo ${REPO} --add-label approved'. Then post one PR comment: 'Correctness review round ${attempt}: approve (${findings.length} non-blocking findings; see the review notes above). Labelled approved; self-hosted CI and the merge queue take it from here.' Do nothing else. Return 'labelled' or the error text.`, { label: `label:#${item.number}`, phase: 'Review', model: 'haiku' })
          log(`#${item.number}: label step: ${String(labelled).slice(0, 120)}`)
        }
        return { ...r, impl: current, approved: true, findings, acceptance }
      }
      if (attempt === MAX_REVIEW_ROUNDS + 1) {
        log(`#${item.number}: ${mustFix.length} must-fix findings remain after ${attempt} rounds; not approved`)
        return { ...r, impl: current, approved: false, findings, acceptance }
      }
      log(`#${item.number}: ${mustFix.length} must-fix findings, fix attempt ${attempt}`)
      const toFix = findings.filter(f => f.severity !== 'nit')
      previous = toFix
      const fix = await agent(fixPrompt(item, plan, current, toFix, attempt, contracts), { label: `fix:#${item.number}:${attempt}`, phase: 'Fix', model: 'opus', schema: IMPL_SCHEMA })
      if (fix && fix.status === 'pr_open') {
        current = { ...current, summary: current.summary + '\n\nFix ' + attempt + ': ' + fix.summary, verification: fix.verification,
          decisions: [current.decisions, fix.decisions].filter(d => d && d !== 'none').join('; ') || 'none',
          triage_notes: [...(current.triage_notes || []), ...(fix.triage_notes || [])], native_check: fix.native_check || current.native_check }
      } else {
        log(`#${item.number}: fix attempt ${attempt} failed; not approved`)
        return { ...r, impl: current, approved: false, findings, acceptance }
      }
    }
  })

return results.filter(Boolean).map(r => ({
  issue: r.item.number, title: r.plan.title, slug: r.plan.slug, approved: !!r.approved,
  pr: r.impl && r.impl.pr, branch: r.impl && r.impl.branch, status: r.impl && r.impl.status,
  summary: r.impl && r.impl.summary, deferred: r.impl && r.impl.deferred, decisions: r.impl && r.impl.decisions,
  triage_notes: r.impl && r.impl.triage_notes, native_check: r.impl && r.impl.native_check,
  must_fix_open: (r.findings || []).filter(f => f.severity === 'must_fix').map(f => f.summary),
  should_fix: (r.findings || []).filter(f => f.severity === 'should_fix').map(f => (f.file || '') + ': ' + f.summary),
  acceptance: r.acceptance, contracts: r.plan.contracts,
}))
