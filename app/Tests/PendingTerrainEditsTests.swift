// Better Cartography — proprietary, see app/LICENSE.
import Testing

@MainActor
struct PendingTerrainEditsTests {
    private enum Invalid: Error, Equatable { case draft, commit }
    @MainActor private final class Validation { var valid = false }

    @Test func allTerrainValidationPrecedesLegacyAndTerrainCommit() throws {
        let terrain = PendingTerrainEdits()
        let first = PendingTerrainEdit()
        let second = PendingTerrainEdit()
        let legacy = PendingDocumentEdits()
        let text = PendingDocumentEdit()
        let style = PendingDocumentEdit()
        let validation = Validation()
        var events: [String] = []
        first.set(in: terrain, validate: { events.append("validate first") },
                  commit: { events.append("accept first") }, discard: {})
        second.set(in: terrain, validate: {
            events.append("validate second")
            if !validation.valid { throw Invalid.draft }
        }, commit: { events.append("accept second") }, discard: {})
        text.set(in: legacy, phase: .text) {
            events.append("text")
            style.set(in: legacy, phase: .style) { events.append("style") }
        }
        #expect(throws: Invalid.draft) { try terrain.flush { legacy.flush() } }
        #expect(events == ["validate first", "validate second"])
        #expect(first.isPending && second.isPending)
        validation.valid = true
        events = []
        try terrain.flush { legacy.flush() }
        #expect(events == ["validate first", "validate second", "text", "style", "accept first", "accept second"])
        #expect(!terrain.hasPendingEdits)
        try terrain.flush { legacy.flush() }
        #expect(events.count == 6)
    }

    @Test func typingReplacesCallbacksWithoutDiscardingTheGesture() throws {
        let terrain = PendingTerrainEdits()
        let edit = PendingTerrainEdit()
        var commits = 0
        var discarded = 0
        for value in 1...30 {
            edit.set(in: terrain, validate: {}, commit: { commits = value }, discard: { discarded += 1 })
        }
        #expect(discarded == 0)
        try edit.flush()
        #expect(commits == 30)
        #expect(discarded == 0)
        edit.cancel()
        #expect(discarded == 0)
        edit.set(in: terrain, validate: {}, commit: { commits += 100 }, discard: { discarded += 1 })
        terrain.cancelAll()
        edit.cancel()
        #expect(discarded == 1)
        #expect(commits == 30)
    }

    @Test func closedDocumentRetiresDraftWithoutEnteringNativeDiscardOrLateCallbacks() {
        let terrain = PendingTerrainEdits()
        let edit = PendingTerrainEdit()
        var calls = 0
        edit.set(in: terrain, validate: { calls += 100 }, commit: { calls += 1000 }, discard: { calls += 1 })
        terrain.cancelAll(discardNative: false)
        #expect(!terrain.hasPendingEdits)
        #expect(!edit.isPending)
        edit.cancel()
        #expect(calls == 0)
        // An explicit open-document cancel continues to discard its preview.
        edit.set(in: terrain, validate: {}, commit: {}, discard: { calls += 1 })
        terrain.cancelAll()
        #expect(calls == 1)
    }

    @Test func failedAcceptanceKeepsTheDraftForCorrectionOrEscape() throws {
        let terrain = PendingTerrainEdits()
        let edit = PendingTerrainEdit()
        let validation = Validation()
        var committed = 0
        var discarded = 0
        edit.set(in: terrain, validate: {}, commit: {
            if !validation.valid { throw Invalid.commit }
            committed += 1
        }, discard: { discarded += 1 })
        #expect(throws: Invalid.commit) { try terrain.flush() }
        #expect(edit.isPending)
        validation.valid = true
        try terrain.flush()
        #expect(committed == 1)
        #expect(discarded == 0)
        #expect(!edit.isPending)
    }

    @Test func registrationChangesAndReentrantFlushCannotReachAWriter() throws {
        let terrain = PendingTerrainEdits()
        let edit = PendingTerrainEdit()
        var committed = 0
        edit.set(in: terrain, validate: { try terrain.flush() }, commit: { committed += 1 }, discard: {})
        #expect(throws: PendingTerrainEditError.reentrantFlush) { try terrain.flush() }
        #expect(committed == 0)
        edit.set(in: terrain, validate: {}, commit: { committed += 1 }, discard: {})
        #expect(throws: PendingTerrainEditError.changedDuringFlush) {
            try terrain.flush {
                edit.set(in: terrain, validate: {}, commit: { committed += 10 }, discard: {})
            }
        }
        #expect(committed == 0)
        try terrain.flush()
        #expect(committed == 10)
    }

    @Test func acceptingAnOldGestureCannotEraseANewerDraft() throws {
        let terrain = PendingTerrainEdits()
        let edit = PendingTerrainEdit()
        var committed = 0
        edit.set(in: terrain, validate: {}, commit: {
            committed += 1
            edit.set(in: terrain, validate: {}, commit: { committed += 10 }, discard: {})
        }, discard: {})
        #expect(throws: PendingTerrainEditError.changedDuringFlush) { try terrain.flush() }
        #expect(committed == 1)
        #expect(edit.isPending)
        try terrain.flush()
        #expect(committed == 11)
    }

    @Test func weakOwnershipAndOwnerReplacementDoNotCommitReleasedViews() throws {
        let first = PendingTerrainEdits()
        let second = PendingTerrainEdits()
        var released: PendingTerrainEdit? = PendingTerrainEdit()
        let edit = PendingTerrainEdit()
        var discarded = 0
        var committed = 0
        released?.set(in: first, validate: {}, commit: { committed += 100 }, discard: {})
        released = nil
        edit.set(in: first, validate: {}, commit: { committed += 1 }, discard: { discarded += 1 })
        edit.set(in: second, validate: {}, commit: { committed += 10 }, discard: { discarded += 1 })
        #expect(discarded == 1)
        try first.flush()
        #expect(committed == 0)
        try second.flush()
        #expect(committed == 10)
    }
}
