export const meta = {
  name: 'm3-round',
  description: 'One round of the M3 Agent v1 loop: Fable plans each issue, Opus implements in a worktree and opens a PR, Opus/Sonnet review, Opus fixes; merging is done by the orchestrator with local CI',
  phases: [
    { title: 'Plan', detail: 'one Fable planner per issue writes code-level guidance', model: 'fable' },
    { title: 'Implement', detail: 'one Opus agent per issue in its own worktree; opens a PR', model: 'opus' },
    { title: 'Review', detail: 'correctness (Opus) and acceptance (Sonnet) reviewers per PR' },
    { title: 'Fix', detail: 'address must-fix findings, then re-review', model: 'opus' },
  ],
}

const MAIN = args.repoDir
const REPO = args.repo
const TODAY = args.today
const ISSUES = args.issues // [{number, hints}]
const ROUND = args.round
const MILESTONE = args.milestone || 'M3.1 - Full Agent' // earliest open milestone in AGENTS.md's sequence (M3.1 → M4 → M5 → M3.5 → M5.5)
const TRIAGE = args.triage || '731' // the triage issue; AGENTS.md process rules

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
  return `You are the planner (Fable) choosing the next batch of GitHub issues for round ${ROUND} of the M3 Agent v1 implementation loop of Better Cartography (${REPO}). Do not implement anything and do not modify files anywhere.

An issue is READY when all of these hold: open; in milestone '${MILESTONE}'; not labelled in-progress, blocked or type:epic (needs-human marks an owner step inside the issue, not an exclusion; defer that step explicitly); every issue listed under its '## Depends on' section is closed, or is open but labelled 'blocked' (its delivered part is on main and only follow-ups remain; treat it as satisfied unless the candidate's body names the specific missing part it needs) (treat '- None' as no dependency; #4 and #40 are closed); and no open pull request references it (check 'gh pr list --repo ${REPO} --state open --json number,title,body,closingIssuesReferences'). Pick at most ${max} ready issues, preferring: (1) issues that unblock the most others (count how many open M3 issues list them under Depends on), (2) a mix of lanes so parallel implementers do not touch the same files (engine: carto-session/capabilities, jobs, commands; Swift: app/Packages/CartoAgent, app/Sources; evaluation: evals/, scripts/, skills/), (3) small bug fixes.

Procedure: 'gh issue list --repo ${REPO} --milestone "${MILESTONE}" --state open --limit 100 --json number,title,labels,body' and the same with --state closed --limit 200 to resolve dependencies; read each candidate with 'gh issue view N --repo ${REPO} --comments' (the dated Amendments section overrides older wording; comments carry pointers from earlier rounds); read ${MAIN}/docs/m3-readiness-review.md §3–§6 and ${MAIN}/docs/m3-status.md to know what is already merged and which contracts exist (ADR 0012 at ${MAIN}/docs/adr/0012-capability-registry-and-operation-contract.md; the manifest under ${MAIN}/engine/crates/carto-session/src/capabilities/; the CartoAgent package under ${MAIN}/app/Packages/CartoAgent).

For each chosen issue write 'hints' (8–20 lines) for its implementation planner: what already exists on main that it must build on (file paths, type names), the architecture decision it must follow from the review, which other issues in this batch touch nearby files and how to stay append-only, and what only a human can do (so it is deferred, not faked). Record in 'notes' which ready issues you left out and why, and which open issues are blocked only by human gates.`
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
    decisions: { type: 'string' }, new_issues: { type: 'array', items: { type: 'integer' } },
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

const ENV = `
## Environment and ground rules
- Repository: ${REPO} (private; gh is authenticated as the owner; git pushes work over HTTPS). Main checkout: ${MAIN}, branch main. You run inside your own git worktree of this repository (under ${MAIN}/.claude/worktrees/...): confirm with pwd. Never edit, build in, check out or commit in the main checkout and never run git commands aimed at it (the isolation guard refuses them); reading its files is fine. Always branch from origin/main after 'git fetch origin'.
- Machine: Apple silicon M3 Max, 16 cores, 64 GB, macOS 27.0.1, Xcode 27.0 (macOS 27.0 SDK), Rust per rust-toolchain.toml, Homebrew GDAL/PROJ/GEOS, xcodegen. Disk: about 120 GB free, shared with other agents; run 'df -h /' before building and stop with status 'blocked' (reason 'disk') if under 15 GB are free. Never run 'cargo clean'.
- Build cache. An immutable snapshot is published at ${MAIN}/.claude/cache/worktree-build/current/{engine/target,app/build} (refreshed after every local CI run). Before the first cargo or xcodebuild command, from your worktree root run 'python3 scripts/worktree-cache.py seed "$PWD"' (APFS-clones the published immutable snapshot of engine/target and app/build; the helper explains the cold fallback if no snapshot exists) and '[ -e testdata/natural-earth ] || cp -c -R ${MAIN}/testdata/natural-earth testdata/natural-earth'. Do not copy a live build directory and do not share a Cargo target between worktrees.
- Quality gates, all mandatory before pushing, from engine/: 'cargo fmt --all --check', 'cargo clippy --workspace --all-targets -- -D warnings', 'cargo test --workspace', and 'cargo run -p carto-core --example schemas -- --check' when a carto-core type or schema changed (run 'make schemas' to regenerate). If you changed anything under app/ or engine/crates/carto-ffi, also run from the repo root 'make bindings' then 'make app' and confirm 'BUILD SUCCEEDED' (xcodebuild output is filtered and 'make app' always exits 0, so grep for that line; CoreSimulator noise is harmless), then 'make app-test'. If the Swift build reports undefined engine symbols right after 'make bindings', run 'make bindings && make app' once more.
- CLI smoke for engine changes, from engine/ (unique NAME): 'cargo run -p carto-cli -- new /tmp/NAME.bcarto --name Demo --crs EPSG:8857', 'add' ../testdata/natural-earth/ne_110m_admin_0_countries.geojson, 'render /tmp/NAME.bcarto --out /tmp/NAME.png', 'export /tmp/NAME.bcarto -o /tmp/NAME.svg'. Look at the PNG with the Read tool.
- Do not run scripts/local-ci.sh, never merge a PR, never push to main. The orchestrator runs local CI serially and merges.
- Git conventions: imperative subject, body explains why, 'Closes #N' for the issue; end every commit message with the Co-Authored-By trailer your attribution rule specifies. PR bodies end with '🤖 Generated with [Claude Code](https://claude.com/claude-code)'.
- Shared files: never edit CHANGELOG.md or docs/m3-status.md on your branch (every branch would conflict with every other and CI trains could not merge). Put your changelog entry in a new file changelog.d/<issue>-<slug>.md (one or two lines, ending with the issue reference). Do not write a per-issue evidence document: the PR body carries what shipped, the exact verification commands and results, the native check steps and the deferred items (AGENTS.md process rules). If an existing file your issue must change is also changed by another in-flight issue (the risks section names them), keep your edits append-only and in your own module files where possible.
- Keep GitHub truthful: when you start, add the label in-progress ('gh issue edit N --repo ${REPO} --add-label in-progress') and comment on the issue with the branch name and what you are about to do; when you open the PR, tick completed '- [ ]' tasks in the issue body and comment with PR link, verification and deferred items. If you discover a bug or gap outside your issue, fix it in your PR when that takes under half an hour; otherwise post one comment on the triage issue #${TRIAGE} ('<area> — <one sentence> — PR #N — <file:line>'). Never file a new issue; leave new_issues empty (AGENTS.md process rules).
- When completely done (after pushing), free disk in YOUR worktree only, from its root: case "$PWD" in *"/.claude/worktrees/"*) rm -rf engine/target app/build app/Packages/CartoEngine/CartoEngineFFI.xcframework app/Packages/CartoEngine/Generated app/Packages/CartoEngine/Sources/CartoEngine/*.swift app/BetterCartography.xcodeproj ;; esac
  If that is refused, say so in your result.
`

function planPrompt(item) {
  return `You are the planner (Fable) for GitHub issue #${item.number} of Better Cartography (${REPO}), round ${ROUND} of the M3 Agent v1 implementation loop. Write code-level implementation guidance for an Opus implementer. Do not implement anything and do not modify files anywhere.

Read, in this order: 'gh issue view ${item.number} --repo ${REPO} --comments' (Context, Depends on, Tasks, Acceptance, Pointers, and the dated 'Amendments' section, which overrides older wording); ${MAIN}/docs/m3-readiness-review.md (§2 what exists, §3 the architecture decisions already taken, §4 the per-issue notes, §5 the new issues); ${MAIN}/AGENTS.md; PLAN.md §3.7 and §4.9; docs/adr/0004 and 0011; docs/m2-status.md section "M3 capability mapping". Then read the actual code under the issue's Pointers in ${MAIN} (read-only) so the guidance matches what exists today: exact files, functions, structs, Session methods, FFI exports, CLI subcommands, Swift types.

Orchestrator hints for this issue:
${item.hints}

Produce:
- slug: kebab-case branch slug, at most 4 words.
- guidance: 20-60 lines, concrete and opinionated: the module/file layout to create, the public types and function signatures (Rust and, where relevant, Swift) with their names, what existing code to extend and how (name the functions), the tests to write and where, how to verify headlessly (commands), what to leave out, and the order of work. Where the issue's Amendments section and the review fixed a decision (Rust-owned registry, runtime-derived Swift tools, revision/change events, job registry, host context, CartoAgent package, proposal staging), repeat the decision explicitly so the implementer cannot drift.
- contracts: the exact public interface other in-flight issues will build on (type names, function signatures, JSON shapes, operation id scheme, event payloads), so parallel implementers converge. Be precise; this text is handed to them verbatim.
- risks: merge-conflict hotspots with other round-${ROUND} issues and how to keep additions append-only; anything only a human or real hardware can do (so the implementer defers it explicitly rather than faking it).

Return the object only.`
}

function implementPrompt(item, plan, contracts) {
  return `Implement GitHub issue #${item.number} ("${plan.title}") of Better Cartography (${REPO}), a Mac-native cartography app with a Rust engine and a Swift app. Finish the whole issue: every Task and every Acceptance bullet, except what a headless coding agent cannot do (real-model qualification on named hardware, cartographer review, owner decisions): defer those explicitly in 'deferred', never fake them with mocks presented as evidence.

Start by reading the issue and its comments: 'gh issue view ${item.number} --repo ${REPO} --comments' (the dated Amendments section overrides older wording), ${MAIN}/docs/m3-readiness-review.md (§2–§4 are the architecture decisions you must follow), ${MAIN}/AGENTS.md, PLAN.md §4.9, docs/adr/0004 and 0011, and every file under Pointers. If the issue changes what a user sees in the app, also read ${MAIN}/design/native-v0.2/README.md and ${MAIN}/docs/design/reviews/698-native-adoption-plan.md, open the board images the issue cites (design/native-v0.2/boards/*.jpg) and the matching concept views under design/native-v0.2/Sources/ (port presentation, never the concept's planner or analysis logic), and in the PR body name the board, list any deviations, and attach an app screenshot beside the matching --demo state, or say why it cannot be captured headlessly and give the exact click path. Follow AGENTS.md exactly: one behaviour in one place (engine logic in carto-session or the crates below it, exposed through carto-ffi for the app and carto-cli for the CLI); every project mutation is a Command with apply/revert; rendering only from the display-list IR; style properties are constants or SQL; Swift 6 strict concurrency, main-actor UI, nonisolated document read/write paths, no force-unwraps outside loadView; unit tests next to the code; local inference only (no cloud provider, no PrivateCloudComputeLanguageModel, no network fallback).

Planner guidance (Fable):
${plan.guidance}

Contracts shared with the other issues in this round (follow them verbatim; if you must deviate, say exactly how in 'decisions' and comment on the issue):
${contracts}

Known risks and conflict hotspots:
${plan.risks || 'none recorded'}

Orchestrator hints:
${item.hints}
${ENV}

## Steps
1. Setup as above. 'git fetch origin && git checkout -b issue-${item.number}-${plan.slug} origin/main'. Comment on the issue that work started on that branch.
2. Implement with tests. Keep the diff focused on the issue; refactor only where the issue needs it.
3. Run every quality gate and the smoke test; fix everything they report. Verify each Acceptance bullet as far as you can headlessly (run the CLI, run the app with launch arguments and read its log where the issue's spike did, render PNGs and look at them). Record exactly what you ran.
4. Commit in meaningful commits and push: 'git push -u origin issue-${item.number}-${plan.slug}'.
5. Open the PR: 'gh pr create --repo ${REPO} --base main --head issue-${item.number}-${plan.slug} --title "<imperative subject>" --body-file <file>'. Body: what changed and why (by area), how it was verified (commands and results), what is deferred and why, exact click-by-click native check steps if the app changed, 'Closes #${item.number}', then the generated-with footer. Add the changelog fragment and the evidence file described above (not CHANGELOG.md / docs/m3-status.md).
6. Update the issue: tick completed tasks in the body ('gh issue view ${item.number} --repo ${REPO} --json body -q .body', edit, 'gh issue edit ${item.number} --repo ${REPO} --body-file <file>') and comment with the PR link, what was done, verification and deferred items. Do not close the issue; the merge closes it.
7. Free disk in your worktree (command above).

Return: issue; status ('pr_open' when the PR exists and all gates passed, else 'blocked' with the reason in summary); pr; branch; summary (what changed by file area, 5-15 lines); verification (commands and results); deferred; decisions (anything that changes PLAN.md §4.2, an ADR or a shared contract, else 'none'); new_issues (numbers you filed); native_check (the exact steps a person or a GUI-driving agent should run in the built app, or 'none').`
}

const LENSES = [
  { key: 'correctness', model: 'opus', focus: 'Your lens is correctness and robustness: logic errors; undo/redo symmetry of new Commands; error paths that leave the project or a transaction in a bad state (no History transaction may stay open across an inference or user wait); FFI and threading (Engine is Sendable; Metal/Skia objects have thread affinity); Swift 6 strict-concurrency violations; local-only inference (any cloud provider, PCC type, network fallback or hidden download is must_fix); regressions in existing behaviour (render_png and SVG output, goldens, CLI commands, package save/load, terrain); and whether the tests exercise the new behaviour or merely compile.' },
  { key: 'acceptance', model: 'sonnet', focus: 'Your lens is acceptance and conventions: go through every Task and every Acceptance bullet of the issue, including its dated Amendments section, and state for each whether the diff satisfies it (cite file and function) or not; check AGENTS.md conventions (engine logic in carto-session or below, exposed in both carto-ffi and carto-cli; mutations as Commands; no engine logic in Swift; rendering only from the display list); check that the shared contracts named in the PR were followed; check that the PR description, CHANGELOG entry and issue comment are accurate about what was verified and what was deferred, and that nothing mocked is presented as qualification evidence.' },
]

function reviewPrompt(item, plan, impl, lens, contracts) {
  return `Review pull request #${impl.pr} (branch ${impl.branch}) of ${REPO}, which implements issue #${item.number} ("${plan.title}"). You are one of two independent reviewers. ${lens.focus}

How to look: 'gh pr view ${impl.pr} --repo ${REPO}' and 'gh pr diff ${impl.pr} --repo ${REPO}'; 'gh issue view ${item.number} --repo ${REPO} --comments' for the spec; ${MAIN}/docs/m3-readiness-review.md §3 for the architecture decisions. Read base versions of files in ${MAIN} (read-only; do not modify or check out anything there). Read the new versions with 'gh api repos/${REPO}/contents/<path>?ref=${impl.branch} --jq .content | base64 -d'. Do not build or run anything; this is a reading review. The PR description is a claim to check, not evidence.

Shared contracts the PR must follow:
${contracts}

Severity: 'must_fix' = a bug, a convention AGENTS.md forbids, a contract deviation, a missing acceptance item the agent could have done, or a test that does not test; 'should_fix' = worth doing now but not blocking; 'nit' = style. Needing a rebase is not a must_fix. Be specific: file, function, what is wrong, what would fix it. Do not pad. Verdict 'approve' when there is no must_fix finding. If you find a real defect outside the PR's scope, post one comment on the triage issue #${TRIAGE} ('<area> — <one sentence> — PR #N — <file:line>') and mention it in 'acceptance'. Never file an issue (AGENTS.md process rules).

User-facing UI: if the PR changes what a user sees in the app, it must name the native concept board it implements (design/native-v0.2/boards/) and include an app screenshot beside the matching concept --demo state, with deviations explained (AGENTS.md, Product design and UX references). A missing board citation or screenshot is a must_fix unless the PR body says why it cannot be captured headlessly and gives the click path instead.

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

Steps: setup; 'git fetch origin && git checkout -B fix-${item.number}-${attempt} origin/${impl.branch}'; if origin/main moved, rebase onto it first; read the issue and the PR diff; make the fixes with tests; run all quality gates (and the app build if app/ or carto-ffi changed); commit (say which findings each commit addresses); 'git push --force-with-lease origin HEAD:${impl.branch}'; post a PR comment listing each finding and what you did, including any you disagree with and why (with evidence); update issue checkboxes if more tasks completed; free disk.

Return: issue; status ('pr_open' if pushed and gates pass, else 'blocked'); pr; branch (the PR branch); summary; verification; deferred; decisions; new_issues; native_check.`
}

// ---------------------------------------------------------------- run
phase('Plan')
let ISSUE_LIST = ISSUES
if (ISSUES === 'auto') {
  const picked = await agent(pickPrompt(args.batch || 6), { label: `pick:round-${ROUND}`, phase: 'Plan', model: 'fable', schema: PICK_SCHEMA })
  if (!picked || !picked.issues || picked.issues.length === 0) {
    log(`Round ${ROUND}: nothing ready. ${picked ? picked.notes : 'picker returned nothing'}`)
    return { picked, results: [] }
  }
  log(`Round ${ROUND}: picked ${picked.issues.map(i => '#' + i.number + ' ' + i.title).join('; ')}. ${picked.notes}`)
  ISSUE_LIST = picked.issues
}
const plans = (await parallel(ISSUE_LIST.map(item => () =>
  agent(planPrompt(item), { label: `plan:#${item.number}`, phase: 'Plan', model: 'fable', schema: PLAN_SCHEMA })))).filter(Boolean)
const contracts = plans.map(p => `### #${p.number} ${p.title}\n${p.contracts || '(none)'}`).join('\n\n')
log(`Round ${ROUND}: planned ${plans.map(p => '#' + p.number).join(', ')}`)

const results = await pipeline(plans,
  (plan) => {
    const item = ISSUE_LIST.find(i => i.number === plan.number)
    return agent(implementPrompt(item, plan, contracts), { label: `implement:#${plan.number}`, phase: 'Implement', model: 'opus', isolation: 'worktree', schema: IMPL_SCHEMA })
      .then(impl => ({ item, plan, impl }))
  },
  async (r) => {
    const { item, plan } = r
    let current = r.impl
    if (!current || current.status !== 'pr_open' || !current.pr) {
      log(`#${item.number}: no PR (${current ? current.status + ': ' + String(current.summary).slice(0, 200) : 'agent returned nothing'})`)
      return { ...r, approved: false, findings: [] }
    }
    let findings = [], acceptance = ''
    for (let attempt = 1; attempt <= 3; attempt++) {
      const reviews = (await parallel(LENSES.filter(lens => args.reviewers === 'both' || lens.key === 'correctness').map(lens => () =>
        agent(reviewPrompt(item, plan, current, lens, contracts), { label: `review:#${item.number}:${lens.key}:${attempt}`, phase: 'Review', model: lens.model, schema: REVIEW_SCHEMA })))).filter(Boolean)
      findings = reviews.flatMap(x => x.findings || [])
      acceptance = reviews.map(x => x.acceptance).join('\n')
      const mustFix = findings.filter(f => f.severity === 'must_fix')
      if (mustFix.length === 0) {
        log(`#${item.number}: approved after review round ${attempt} (${findings.length} non-blocking findings)`)
        return { ...r, impl: current, approved: true, findings, acceptance }
      }
      if (attempt === 3) {
        log(`#${item.number}: ${mustFix.length} must-fix findings remain after ${attempt} rounds; not approved`)
        return { ...r, impl: current, approved: false, findings, acceptance }
      }
      log(`#${item.number}: ${mustFix.length} must-fix findings, fix attempt ${attempt}`)
      const toFix = findings.filter(f => f.severity !== 'nit')
      const fix = await agent(fixPrompt(item, plan, current, toFix, attempt, contracts), { label: `fix:#${item.number}:${attempt}`, phase: 'Fix', model: 'opus', isolation: 'worktree', schema: IMPL_SCHEMA })
      if (fix && fix.status === 'pr_open') {
        current = { ...current, summary: current.summary + '\n\nFix ' + attempt + ': ' + fix.summary, verification: fix.verification,
          decisions: [current.decisions, fix.decisions].filter(d => d && d !== 'none').join('; ') || 'none',
          new_issues: [...(current.new_issues || []), ...(fix.new_issues || [])], native_check: fix.native_check || current.native_check }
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
  new_issues: r.impl && r.impl.new_issues, native_check: r.impl && r.impl.native_check,
  must_fix_open: (r.findings || []).filter(f => f.severity === 'must_fix').map(f => f.summary),
  should_fix: (r.findings || []).filter(f => f.severity === 'should_fix').map(f => (f.file || '') + ': ' + f.summary),
  acceptance: r.acceptance, contracts: r.plan.contracts,
}))
