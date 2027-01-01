# Replay Catalog search and Add

Use the fixed offline suite before qualifying a provider. The HTML report runs locally. It needs no server, account or model. Its companion JSON includes every warm sample and the first three dataset IDs and listing states.

## Engine run

From the checkout root with Cargo dependencies cached, run

```sh
(cd engine && cargo build --release --locked --offline -p carto-catalog --example catalog-replay)
python3 scripts/catalog/replay.py --engine engine/target/release/examples/catalog-replay \
  --output /tmp/catalog-engine --repetitions 3
```

Open `/tmp/catalog-engine/index.html`. For one raw size, use `carto --offline catalog replay --rows 1000 --repetitions 3`. The portable example and CLI call the same engine entry point.

Add `--faults` on a configured engine development host for the session tests. Install the matching DuckDB httpfs extension first. Replay sets `CARTO_REQUIRE_HTTPFS=1` so that skipping the Overture schema-drift check fails the run. They use the pinned #335 fixtures and loopback only. The report records completed cases and #363 transfer counters for the interrupted Places download, including observed body and wire bytes, process high-water mark, peak buffer, checkpoint reuse and staging. A test failure, skipped case or missing usage prevents publication. Upload only the report, never the temporary package, logs with provider input, credentials or job journal.

## Mac run

Run the **Mac app smoke** workflow on the branch, or follow its engine, bindings and sample setup and run `scripts/mac-ui-smoke.sh`. Setup can fetch dependencies and the pinned Tetons sample. Replay itself uses an isolated smoke document and loopback. Keep the workflow summary, `catalog-report` and the four comparison captures.

1. The scripted local SDK asks “Get trails and elevation here”. Check the conversation in `catalog-assistant.png`. Dismiss the compact inspector, inspect `catalog-assistant-card.png`, then compare `catalog-replay.png` after Open in Catalog. The report says whether the accessibility press opened Catalog or the controller had to open it. The proposed dataset and plan stay selected. No job starts.
2. The tester selects the pinned fixture Places control instead of downloading the suggested providers. Review `catalog-add.png`, then compare `catalog-transfer.png` after Stop and reopen. The smoke host starts Add and Resume through the same model as the buttons.
3. The host checks exact job, plan, role, layer, snapshot and revision evidence. It rejects duplicate or stale delivery. Prepare Offline must remain ready after Save As and reopening without the fixture or journal. This verifies the Places control only.
4. Review **Compact window accessibility** at the top of the report, even when the Mac suite passed. **Observed** means the smoke host saw the requested control or focus change. **Needs review** means it did not. **Not recorded** means the report lacks a valid observation. Repeat manually using Tab, Shift-Tab and Return. With VoiceOver, check that the card's Open in Catalog, search, selected result, rights, Add state or refusal, Stop, Resume and offline status are spoken in context. Check that focus returns to the selected result and no navigation step authorizes a download. Record version, machine and observed failures separately. In-process accessibility inspection cannot verify speech.

The dashboard separates two native paths. **Raw search** requests 20 results with the original query, matching the Rust comparison. **Search field** uses the normal 50-result page and submits the question through keyword interpretation and collection resolution. Each submission starts with a fresh search model on the same warmed index, so a previous question cannot supply its area or filters. A keyword search can issue several requests to the local index and can rank results differently. Both paths report misses and latency independently.

Native measurements use the app's search model, including scheduling, request encoding, UniFFI, the session and result decoding. They end when observable state settles, before paint. Mac smoke uses a debug app and the workflow's release engine. Search disables inference. The scripted Assistant run has a separate result. An installed local model requires a separate opt-in run with model revision, cold load and warm latency recorded. Keep authorized provider probes separate too. See [source health](catalog-registry.md) for the opt-in policy.

## Read the scores

- Each fresh index contains exactly 1,000, 10,000 or 50,000 records including bundled sources. Synthetic WMS records require rights review. The paging regression checks 200 distinct results including hostile metadata, continuing beyond page one.
- Cold index construction and first search precede one complete warm-up. The starting question rotates by 17 positions on each measured pass. Warm p50 and p95 use nearest rank across the individual timings. The process peak includes earlier work in the same Mac process. Rust uses a fresh process per size. There is no OS cache flush.
- Top-three relevance counts a hit on any expected ID among available and restricted questions. It measures retrieval of a relevant source, including partial answers to compound requests. The 90% goal and 200 ms warm native p95 target are advisory. Review every miss. Engine timings alone cannot qualify a Mac.
- False availability flags supported results for absent data or a restricted expected source returned as supported. A listing cannot confirm usable cells, rights or successful acquisition. Ambiguous questions are shown separately. The engine has no HTTP client. Native replay denies and counts HTTP attempts on the search worker. An attempted request fails the run.
- The dashboard checks the SHA-256 of the embedded questions against the checkout before scoring. When given both `--native` and `--engine`, it also checks the top three IDs and listing states match at each size. Compare runs with matching corpus digest, build settings and hardware. Keep the report alongside the commit used to build the runner. No performance claim transfers from a simulator or loopback to a live service.

### Retired edition baseline

The original corpus (SHA-256 starting `904d2ce6`) labelled q12 available. At `9ef29f5a` Rust returned the supported Overture Buildings listing at all three sizes. This scored 55 of 55 relevant sources with zero availability flags. The requested 2026-09-23.1 edition was retired. The corrected corpus classifies q12 as restricted and keeps the same words and expected ID.

At `cd06ac35` all three sizes raised an availability flag because the engine offered the supported replacement without distinguishing it from the retired edition. Search now identifies the exact retired release, marks the replacement for review before availability filtering and preserves the pinned release ID. The separate Assistant test checks the retired edition warning before any download.

### Catalog expansion

The questions and stable IDs are unchanged. Direct USGS 1 m discovery makes q45 and q46 available. The separate OpenTopography route still requires eligibility review. GEBCO 2026 supplies the global bathymetry requested in q58. The four general Sentinel questions (q40–42 and q63) accept either listed Level-2A collection. Landsat (q47 and q48) remains restricted because the selected account must approve Requester Pays. Compare availability and rank across runs with the same corpus digest.

## Extend the suite

Append a stable ID and reviewed expectation to `testdata/catalog-replay/questions.json`. Keep previous IDs and expected answers unless the supported catalog changes. Include ambiguous wording, unavailable data and at least one non-English prompt. Add provider-specific loopback tests under `carto-session` and register each deterministic test name in `FAULTS` in `scripts/catalog/replay.py`. Never register a live or ignored test. Run `python3 -m unittest scripts.tests.test_catalog_replay` and `cargo test -p carto-catalog --lib catalog_replay` from their respective roots. Rebuild both native bindings and the example when changing the corpus.
