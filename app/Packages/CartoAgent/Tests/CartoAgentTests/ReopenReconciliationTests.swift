// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct ReopenReconciliationTests {
    @Test func checkpointsRespectTheirPromptDeletionAndFreshRequests() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
        let seeded = try ConversationFixtures.seed(store)
        let checkpoint = ConversationEvent(conversationID: seeded.conversation, kind: .workflowCheckpoint,
                                           payload: .bounded(#"{"version":1}"#, limit: 128))
        #expect(throws: ConversationStoreError.self) {
            try store.recordCheckpoint(checkpoint, originalEventID: seeded.prompt + 1)
        }
        try store.recordCheckpoint(checkpoint, originalEventID: seeded.prompt)
        for _ in 0..<210 {
            try store.record(.init(conversationID: seeded.conversation, kind: .agentResponse, text: "history"))
        }
        #expect(store.workflowCheckpoint(conversationID: seeded.conversation)?.payload == checkpoint.payload)
        try store.record(.init(conversationID: seeded.conversation, runID: seeded.run, kind: .workflowStep))
        #expect(store.isWorkflowStep(seeded.run))
        let next = try store.record(.init(conversationID: seeded.conversation, kind: .userPrompt, text: "New request"))
        #expect(store.workflowCheckpoint(conversationID: seeded.conversation) == nil)
        #expect(throws: ConversationStoreError.self) {
            try store.recordCheckpoint(checkpoint, originalEventID: seeded.prompt)
        }
        try store.recordCheckpoint(checkpoint, originalEventID: next)
        try store.removeConversation(seeded.conversation)
        #expect(store.workflowCheckpoint(conversationID: seeded.conversation) == nil)
        #expect(throws: ConversationStoreError.self) {
            try store.recordCheckpoint(checkpoint, originalEventID: next)
        }
    }

    @Test func reopeningInterruptsRunsAndExpiresApprovalsWithoutResumingThem() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let seeded: (conversation: UUID, run: UUID, prompt: Int64)
        let approval = UUID()
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            seeded = try ConversationFixtures.seed(store)
            try store.requestApproval(ApprovalRecord(id: approval, runID: seeded.run,
                                                     key: OperationKey(runID: seeded.run, index: 1),
                                                     capabilityID: "layer.tree.remove",
                                                     effect: "staged_destructive_edit", bindingSHA256: "b"))
            #expect(store.pendingApprovals().count == 1)
            // The process ends here, mid-run.
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
        #expect(report.interruptedRuns == [seeded.run])
        #expect(report.expiredApprovals == [approval])
        #expect(store.run(seeded.run)?.state == .interrupted)
        #expect(store.pendingApprovals().isEmpty)
        let expired = try #require(store.approvals(runID: seeded.run).first)
        #expect(expired.state == .expired)
        #expect(expired.expiryReason == EffectReconciler.reopenedReason)
        // An old approval can never be granted afterwards.
        #expect(throws: ConversationStoreError.notFound("pending approval \(approval.key)")) {
            try store.resolveApproval(approval, state: .granted, reason: nil)
        }
        // Nothing ran: no new tool call or effect after reopening.
        let kinds = store.events(conversationID: seeded.conversation).map(\.kind)
        #expect(kinds.filter { $0 == .toolCall }.count == 1)
        #expect(!kinds.contains(.effectCommitted))
        #expect(kinds.contains(.runInterrupted) && kinds.contains(.approvalExpired))
        // Reopening again changes nothing.
        let (_, again) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
        #expect(again.isEmpty)
    }

    @Test func preparedEffectsTakeTheirJobsRecordedOutcomes() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            run = try ConversationFixtures.seed(store).run
            let jobs = ["j-done", "j-failed", "j-cancelled", "j-lost", nil] as [String?]
            for (index, job) in jobs.enumerated() {
                try store.setEffect(OperationKey(runID: run, index: index + 1), status: .prepared, jobID: job,
                                    revisionBefore: 3, revisionAfter: nil, flags: [], capabilityID: "export.raster.run")
            }
        }
        let key = { (index: Int) in OperationKey(runID: run, index: index) }
        let source = FakeJobOutcomeSource([
            "j-done": JobOutcome(jobID: "j-done", kind: "export", capabilityID: "export.raster.run", state: "completed",
                                 outputs: ["/Users/someone/Maps/out.png"]),
            "j-failed": JobOutcome(jobID: "j-failed", kind: "export", capabilityID: "export.raster.run", state: "failed"),
            "j-cancelled": JobOutcome(jobID: "j-cancelled", kind: "export", capabilityID: "export.raster.run",
                                      state: "cancelled"),
            // j-lost has no record: its outcome is unknown.
        ])
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, jobs: source)
        #expect(report.committed == [key(1)])
        #expect(report.failed == [key(2), key(3)])
        #expect(report.unknown == [key(4)])
        #expect(report.abandoned == [key(5)])
        #expect(store.effect(key(1))?.status == .committed)
        #expect(store.effect(key(2))?.status == .failed)
        #expect(store.effect(key(4))?.status == .unknown)
        #expect(store.effect(key(4))?.flags == [EffectFlag.requiresInspection])
        #expect(store.effect(key(5))?.status == .prepared)
        #expect(store.effect(key(5))?.flags == [EffectFlag.abandoned])
        let committed = store.allEvents().last { $0.operationKey == key(1) && $0.kind == .effectCommitted }
        #expect(committed?.payload?.json.contains("~/Maps/out.png") == true)
        #expect(committed?.payload?.json.contains("someone") == false)

        // Unknown is never retried or resolved by a later open, even if a record
        // appears: it waits for inspection.
        var later = source
        later.outcomes["j-lost"] = JobOutcome(jobID: "j-lost", kind: "export", capabilityID: "export.raster.run",
                                              state: "completed")
        let (reopened, again) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, jobs: later)
        #expect(again.isEmpty)
        #expect(reopened.effect(key(4))?.status == .unknown)
        #expect(reopened.effect(key(5))?.status == .prepared)
    }

    @Test func aLiveOrUnknownEffectJobIsUnknown() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            run = try ConversationFixtures.seed(store).run
            try store.setEffect(OperationKey(runID: run, index: 1), status: .prepared, jobID: "j1", revisionBefore: nil,
                                revisionAfter: nil, flags: [])
            try store.setEffect(OperationKey(runID: run, index: 2), status: .prepared, jobID: "j2", revisionBefore: nil,
                                revisionAfter: nil, flags: [])
        }
        let source = FakeJobOutcomeSource([
            "j1": JobOutcome(jobID: "j1", kind: "export", capabilityID: "export.svg.run", state: "unknown_effect"),
            "j2": JobOutcome(jobID: "j2", kind: "import", capabilityID: "terrain.layer.import", state: "running"),
        ])
        let (_, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, jobs: source)
        #expect(report.unknown == [OperationKey(runID: run, index: 1), OperationKey(runID: run, index: 2)])
    }

    @Test func completedExportsSurviveReopeningAnOlderUnsavedMapWithoutReplay() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let exports = ["export.raster.run", "export.svg.run", "export.raster_remote.run", "export.svg_remote.run"]
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3)
            let conversation = try store.createConversation(title: "Completed exports")
            run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model,
                                     goal: nil, baseRevision: 4)
            for (index, capability) in exports.enumerated() {
                // The real export reports the current map revision even though
                // the output is external. Revision 4 was never saved to the map.
                try store.setEffect(OperationKey(runID: run, index: index + 1), status: .committed,
                                    jobID: "completed-export-\(index)", revisionBefore: 4, revisionAfter: 4,
                                    flags: [], capabilityID: capability)
            }
            try store.endRun(run, state: .completed, finalRevision: 4, transcript: nil)
        }
        // No output files or live job source exist in this test: only previously
        // recorded native completion is authoritative, never filesystem guesses.
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3)
        #expect(report.isEmpty)
        #expect(store.run(run)?.state == .completed)
        #expect(try !store.documentHasUnresolvedEffects())
        for index in exports.indices {
            let effect = try #require(store.effect(OperationKey(runID: run, index: index + 1)))
            #expect(effect.status == .committed && effect.flags.isEmpty)
        }
        #expect(!store.allEvents().contains { $0.kind == .toolCall })
        let (_, again) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3)
        #expect(again.isEmpty)
    }

    @Test func unfinishedAndUnknownExportsStillRequireInspection() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3)
            let conversation = try store.createConversation(title: "Unfinished exports")
            run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model,
                                     goal: nil, baseRevision: 4)
            try store.setEffect(OperationKey(runID: run, index: 1), status: .prepared, jobID: nil,
                                revisionBefore: 4, revisionAfter: nil, flags: [], capabilityID: "export.raster.run")
            try store.setEffect(OperationKey(runID: run, index: 2), status: .prepared, jobID: "live-export",
                                revisionBefore: 4, revisionAfter: nil, flags: [], capabilityID: "export.svg.run")
            try store.setEffect(OperationKey(runID: run, index: 3), status: .unknown, jobID: "unknown-export",
                                revisionBefore: 4, revisionAfter: 4, flags: [EffectFlag.requiresInspection],
                                capabilityID: "export.raster_remote.run")
            try store.endRun(run, state: .failed, finalRevision: 4, transcript: nil)
        }
        let jobs = FakeJobOutcomeSource([
            "live-export": JobOutcome(jobID: "live-export", kind: "export", capabilityID: "export.svg.run", state: "running"),
            // A later job record cannot silently settle an already unknown effect.
            "unknown-export": JobOutcome(jobID: "unknown-export", kind: "export", capabilityID: "export.raster_remote.run", state: "completed"),
        ])
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3, jobs: jobs)
        #expect(report.abandoned == [OperationKey(runID: run, index: 1)])
        #expect(report.unknown == [OperationKey(runID: run, index: 2)])
        #expect(store.effect(OperationKey(runID: run, index: 1))?.status == .prepared)
        #expect(store.effect(OperationKey(runID: run, index: 2))?.status == .unknown)
        #expect(store.effect(OperationKey(runID: run, index: 3))?.status == .unknown)
        #expect(try store.documentHasUnresolvedEffects())
        #expect(!store.allEvents().contains { $0.kind == .toolCall })
    }

    @Test func committedEffectsAboveTheReopenedRevisionAreNotInTheDocument() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 3)
            run = try ConversationFixtures.seed(store).run
            try store.setEffect(OperationKey(runID: run, index: 1), status: .committed, jobID: nil, revisionBefore: 3,
                                revisionAfter: 4, flags: [])
            try store.setEffect(OperationKey(runID: run, index: 2), status: .committed, jobID: nil, revisionBefore: 4,
                                revisionAfter: 5, flags: [])
            // Saved at revision 4, then the app quit without saving revision 5.
            try #require(try store.recordSave(revision: 4))
            try store.endRun(run, state: .completed, finalRevision: 5, transcript: nil)
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 4)
        #expect(report.inDocument == [OperationKey(runID: run, index: 1)])
        #expect(report.notInDocument == [OperationKey(runID: run, index: 2)])
        #expect(report.unknown == [OperationKey(runID: run, index: 2)])
        #expect(store.effect(OperationKey(runID: run, index: 1))?.status == .committed)
        #expect(store.effect(OperationKey(runID: run, index: 1))?.flags == [EffectFlag.inDocument])
        // Not provably in the document: unknown, for inspection, never redone.
        #expect(store.effect(OperationKey(runID: run, index: 2))?.status == .unknown)
        #expect(store.effect(OperationKey(runID: run, index: 2))?.flags
            == [EffectFlag.notInDocument, EffectFlag.requiresInspection])
    }
}
