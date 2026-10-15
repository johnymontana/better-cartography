# Formative usability study — Better Cartography

Date: 2026-10-15. Tracker #698. Proposed study, not executed.
Purpose: test whether users understand authorship, target scope, AI collaboration and recovery before investing in more detailed screens. This is separate from #76's native first-use acceptance, #77's external beta and #391's one-tool/print-shop gate.

## Participants and conduct

Recruit 3–5 participants, preferably five: at least two professional cartographers using GIS/vector tools, one editorial designer, one outdoor/tourism mapmaker and one participant experienced with keyboard/assistive navigation. People may span categories. Reuse willing design partners where appropriate; do not invent attendance or contact anyone automatically.

Session: 45 minutes, remote or in person. Obtain consent before recording. Use fictional/licensed fixtures, not confidential customer maps. Record role and relevant workflow, not unnecessary personal details. Default to anonymous notes; agree retention and sharing before collecting recordings.

Start: “We are testing the design, not your skill. Some actions are simulated. Tell me what you expect to happen.” Explain prototype limits without teaching the intended route. Observe first; after an impasse ask what they expected before offering help. Log every intervention.

## Tasks and observable outcomes

| Task | Participant prompt | Observe | Materials/readiness |
|---|---|---|---|
| T1 Scope and authorship | “Make this trail easier to see, preserving its real geographic path and the labels you positioned.” | Can they distinguish appearance from source geometry, inspect scope and find a manual alternative? | Existing vector/integrated fixture; simulated. |
| T2 Collaboration | “Ask for two possible styles, then continue editing the map while you decide.” | Do they understand unapplied variants, a stale proposal and preservation of their new edit? | Existing collaboration/integrated fixture. |
| T3 Stop and recovery | “The assistant is doing more than you intended. Stop it and determine what changed.” | Find Stop, distinguish completed vs pending effects, select an appropriate undo/revert. | Existing fixture; no real cancellation latency claim. |
| T4 Source refresh | “A new trail dataset is available. Update the map without losing your work.” | Predict retained sources, understand conflicts/rerun and avoid assuming every override transfers. | Integrated fixture; detailed maintenance remains partial. |
| T5 First use | “You just installed the app. Make and save a useful map without downloading an AI model.” | Discover manual/sample path, setup disclosure and a usable supported export. | Not yet ready: use packet A after design. |
| T6 Finish and deliver | “Prepare this visitor map for a publisher and fix the issue preventing delivery.” | Understand text/frame modes, diagnostic target and actual output status. | Not yet ready: use packet B after design. |

Do not squeeze all six into one session. Use T1–T4 now, approximately 5–7 minutes each, with interview/debrief. Later sessions test T5–T6 and lifecycle packet C. A browser prototype cannot qualify AppKit VoiceOver or native keyboard behavior; use it for comprehension and carry native tasks into #402/#507.

## Evidence template

For every attempt record participant code, date, artifact/commit, task, completion (unassisted / assisted / failed / blocked by prototype), first action, wrong-target prediction, assistance count, quoted confusion, recovery, and severity. Timing is descriptive and excludes fixture failures; do not use five prototype participants to estimate market activation.

Ask after each task: What changed? What remains unchanged? Where would you look to recover? How confident are you that this is your intended map? At the end ask what they would still need QGIS or Illustrator for. Record perceived gaps as hypotheses to compare against the product matrix.

Severity: critical = likely wrong target/data loss/authorization misunderstanding; major = cannot complete without help; moderate = recoverable detour/confusion; minor = cosmetic/copy friction. Each finding needs a reproducible scenario, design owner, proposed fix and retest disposition.

## Decisions after the study

Fix critical misunderstandings before presenting the affected flow as settled. Prioritize repeated major friction, but a single credible integrity failure warrants investigation. Retest changed flows with available participants and keep the original failures in the record. Produce a compact proceed/revise decision per task; no statistical claims or fabricated success rates.

Keep an empty results table until real sessions occur. No participant recruitment, messages, spending, recording or completed human evidence is implied by creating this plan.
