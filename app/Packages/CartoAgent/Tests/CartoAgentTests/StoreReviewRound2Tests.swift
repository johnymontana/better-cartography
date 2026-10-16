// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Reconciliation against the opening revision, scheduled retention, what an import
/// brings over, bounded transcripts and eviction order (#324 review round 2).
@Suite(ConversationFixtureLifetime())
struct StoreReviewRound2Tests {
    static let kib = 1024

    /// The map was saved at 10; an earlier session committed 11 and 12 and quit
    /// without saving. This session reopens at 10, edits up to 15, and only then
    /// opens the history: 11 and 12 are still not in the document.
    @Test func reconciliationUsesTheRevisionTheDocumentOpenedAt() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            run = try ConversationFixtures.seed(store).run
            try store.setEffect(OperationKey(runID: run, index: 1), status: .committed, jobID: nil,
                                revisionBefore: 10, revisionAfter: 11, flags: [])
            try store.setEffect(OperationKey(runID: run, index: 2), status: .committed, jobID: nil,
                                revisionBefore: 11, revisionAfter: 12, flags: [])
            try store.endRun(run, state: .completed, finalRevision: 12, transcript: nil)
        }

        let session = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                                  jobs: FakeJobOutcomeSource())
        // Another document's opening revision is not this one's.
        session.documentOpened(documentID: ConversationFixtures.documentID(), revision: 99)
        session.documentOpened(documentID: id.uppercased(), revision: 10)
        // Five manual edits later the sheet (or the runner) asks for the store.
        let store = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 15,
                                                   packagePath: nil))
        #expect(session.report?.notInDocument == [OperationKey(runID: run, index: 1), OperationKey(runID: run, index: 2)])
        #expect(store.effect(OperationKey(runID: run, index: 2))?.flags
            == [EffectFlag.notInDocument, EffectFlag.requiresInspection])
        #expect(store.effect(OperationKey(runID: run, index: 2))?.status == .unknown)
        let revision = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT revision FROM sessions ORDER BY rowid DESC LIMIT 1").first?.uint("revision")
        }
        #expect(revision == 10)
    }

    /// Without `documentOpened` (an untitled map) the revision passed in is used.
    @Test func withoutAnOpeningRevisionTheCurrentOneIsUsed() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 1)
            run = try ConversationFixtures.seed(store).run
            try store.setEffect(OperationKey(runID: run, index: 1), status: .committed, jobID: nil,
                                revisionBefore: 1, revisionAfter: 2, flags: [])
            try #require(try store.recordSave(revision: 2))
        }
        let session = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                                  jobs: FakeJobOutcomeSource())
        _ = try session.store(documentID: id, parentDocumentID: nil, currentRevision: 2, packagePath: nil)
        #expect(session.report?.notInDocument.isEmpty == true)
        #expect(session.report?.inDocument == [OperationKey(runID: run, index: 1)])
    }

    /// A map whose history is never opened again is still pruned: the app starts
    /// the schedule at launch, and its first pass runs at once.
    @Test func scheduledRetentionPrunesAStoreNoOneOpened() async throws {
        let directory = try TemporaryDirectory()
        let clock = TestClock()
        let id = ConversationFixtures.documentID()
        do {
            let service = ConversationFixtures.service(directory, clock: clock)
            let (store, _) = try ConversationFixtures.open(service, id)
            let completed = try ConversationFixtures.seed(store, title: "Old")
            try store.endRun(completed.run, state: .completed, finalRevision: 3, transcript: nil)
            try service.setRetention(RetentionPolicy(days: 30))
            #expect(store.conversations().count == 1)
        }
        clock.advance(days: 40)
        // A later launch: this service never opens the map's history itself.
        let launched = ConversationFixtures.service(directory, clock: clock)
        let task = launched.scheduleRetention(every: .seconds(3600))
        defer { task.cancel() }
        var remaining = -1
        for _ in 0..<250 {
            remaining = try launched.open(id, create: false).conversations().count
            if remaining == 0 { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(remaining == 0, "the scheduled pass did not prune the unopened store")
        task.cancel()
        await task.value
    }

    /// Nothing comes over live from the original: a running run is interrupted,
    /// unfinished effects are settled, and every effect is flagged imported so this
    /// store's reconciliation (with this map's revisions and jobs) leaves it alone.
    @Test func importingSettlesTheOriginalsLiveState() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let parentID = ConversationFixtures.documentID()
        let childID = ConversationFixtures.documentID()
        let (parent, _) = try ConversationFixtures.open(service, parentID)
        let seeded = try ConversationFixtures.seed(parent)  // its run is still running
        let abandoned = OperationKey(runID: seeded.run, index: 1)
        let withJob = OperationKey(runID: seeded.run, index: 2)
        let committed = OperationKey(runID: seeded.run, index: 3)
        try parent.setEffect(abandoned, status: .prepared, jobID: nil, revisionBefore: 3, revisionAfter: nil, flags: [])
        try parent.setEffect(withJob, status: .prepared, jobID: "job-1", revisionBefore: 3, revisionAfter: nil, flags: [])
        try parent.setEffect(committed, status: .committed, jobID: nil, revisionBefore: 3, revisionAfter: 99, flags: [])

        #expect(try service.importHistory(from: parentID, into: childID) == 1)
        let child = try service.open(childID, create: false)
        #expect(child.run(seeded.run)?.state == .interrupted)
        #expect(child.run(seeded.run)?.endedAt != nil)
        #expect(child.events(conversationID: seeded.conversation).contains {
            $0.kind == .runInterrupted && $0.runID == seeded.run
                && $0.payload?.json.contains(ConversationService.importedReason) == true
        })
        #expect(child.effect(abandoned)?.status == .prepared)
        #expect(child.effect(abandoned)?.flags == [EffectFlag.imported, EffectFlag.abandoned])
        #expect(child.effect(withJob)?.status == .unknown)
        #expect(child.effect(withJob)?.flags == [EffectFlag.imported, EffectFlag.requiresInspection])
        #expect(child.effect(committed)?.status == .committed)
        #expect(child.effect(committed)?.flags == [EffectFlag.imported])

        // Reopening the copy, at a revision far below the original's, changes nothing
        // of what was imported, even with a job table that knows "job-1".
        let jobs = FakeJobOutcomeSource(["job-1": JobOutcome(jobID: "job-1", kind: "export",
                                                             capabilityID: "export.raster.run", state: "completed")])
        let (reopened, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), childID,
                                                               revision: 0, jobs: jobs)
        #expect(report.interruptedRuns.isEmpty)
        #expect(report.notInDocument.isEmpty)
        #expect(report.unknown.isEmpty)
        #expect(report.abandoned.isEmpty)
        #expect(report.committed.isEmpty)
        #expect(reopened.effect(withJob)?.status == .unknown)
        #expect(reopened.effect(committed)?.flags == [EffectFlag.imported])
        // The original keeps its own live state.
        #expect(parent.run(seeded.run)?.state == .running)
        #expect(parent.effect(withJob)?.status == .prepared)
        #expect(parent.effect(committed)?.flags.isEmpty == true)
    }

    /// Tool arguments and outputs in the stored transcript are bounded like the
    /// events' payloads, so a feature dump is not kept whole.
    @Test func storedTranscriptsBoundToolArgumentsAndOutputs() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let run = try ConversationFixtures.seed(store).run
        let bigArguments = #"{"features":""# + String(repeating: "x", count: 20_000) + #""}"#
        let bigOutput = String(repeating: "y", count: 40_000)
        let small = Transcript.ToolCall(id: "c0", toolName: "countLayers", arguments: try GeneratedContent(json: "{}"))
        let big = Transcript.ToolCall(id: "c1", toolName: "dumpFeatures", arguments: try GeneratedContent(json: bigArguments))
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(id: "p1", segments: [.text(Transcript.TextSegment(id: "p1-s", content: "Dump it"))])),
            .toolCalls(Transcript.ToolCalls(id: "tc1", [small, big])),
            .toolOutput(Transcript.ToolOutput(id: "c1", toolName: "dumpFeatures", segments: [
                .text(Transcript.TextSegment(id: "o1-s", content: bigOutput)),
                .text(Transcript.TextSegment(id: "o2-s", content: "after the budget")),
            ])),
            .toolOutput(Transcript.ToolOutput(id: "c0", toolName: "countLayers", segments: [
                .text(Transcript.TextSegment(id: "o3-s", content: "3 layers")),
            ])),
        ])
        try store.endRun(run, state: .completed, finalRevision: nil, transcript: transcript)
        let stored = try #require(store.run(run)?.transcript)

        guard case .toolCalls(let calls) = stored.first(where: { $0.id == "tc1" }) else {
            Issue.record("tool calls missing")
            return
        }
        let arguments = calls.map { $0.arguments.jsonString }
        #expect(arguments.first == "{}")
        let bounded = try #require(arguments.last)
        #expect(bounded.utf8.count < BoundedJSON.argumentLimit + 512)
        let marker = try #require(try JSONSerialization.jsonObject(with: Data(bounded.utf8)) as? [String: Any])
        #expect(marker["truncated"] as? Bool == true)
        #expect((marker["bytes"] as? Int ?? 0) > BoundedJSON.argumentLimit)
        #expect((marker["sha256"] as? String)?.count == 64)
        #expect((marker["prefix"] as? String)?.hasPrefix(#"{""#) == true)

        let outputs: [String] = stored.compactMap { entry -> [String]? in
            guard case .toolOutput(let output) = entry else { return nil }
            return output.segments.compactMap { segment in
                if case .text(let text) = segment { text.content } else { nil }
            }
        }.flatMap { $0 }
        #expect(outputs.count == 3)
        #expect(outputs[0].utf8.count < BoundedJSON.resultLimit + 256)
        #expect(outputs[0].contains("[truncated: 40000 bytes, sha256 "))
        // The output's budget is spent: the next segment keeps only its marker.
        #expect(outputs[1].hasPrefix("\u{2026} [truncated: 16 bytes"))
        #expect(outputs[2] == "3 layers")

        let raw = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT transcript_json FROM runs").compactMap { $0.string("transcript_json") }
        }.joined()
        #expect(raw.utf8.count < 40 * Self.kib)
    }

    /// The attachment added last is the newest, whichever event it belongs to.
    @Test func evictionFollowsTheOrderAttachmentsWereAdded() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        try service.setRetention(RetentionPolicy(days: nil, maxThumbnailBytesPerDocument: 250 * Self.kib))
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        let later = try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run,
                                                       kind: .toolResult))
        let first = try store.addAttachment(eventID: later, kind: "thumbnail", mime: "image/png",
                                            data: Data(repeating: 1, count: 100 * Self.kib), revision: nil)
        let second = try store.addAttachment(eventID: later, kind: "thumbnail", mime: "image/png",
                                             data: Data(repeating: 2, count: 100 * Self.kib), revision: nil)
        // Added last, to the earliest event (a result that arrived late).
        let third = try store.addAttachment(eventID: seeded.prompt, kind: "thumbnail", mime: "image/png",
                                            data: Data(repeating: 3, count: 100 * Self.kib), revision: nil)
        #expect(store.attachmentData(first) == nil)
        #expect(store.attachmentData(second) != nil)
        #expect(store.attachmentData(third) == Data(repeating: 3, count: 100 * Self.kib))
        // The cross-document budget orders by when each was added, too.
        #expect(store.liveAttachments().map(\.id) == [second, third])
    }
}
