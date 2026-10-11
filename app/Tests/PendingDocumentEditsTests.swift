// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct PendingDocumentEditsTests {
    @Test func immediateSaveIncludesTextAndStyleWithoutASecondCommit() async throws {
        let edits = PendingDocumentEdits()
        let text = PendingDocumentEdit()
        let style = PendingDocumentEdit()
        var engineColor = "#90caf9"
        var inspectorColor = "#a9d3f2"
        var commits = 0
        let commit: @MainActor () -> Void = {
            engineColor = inspectorColor
            commits += 1
        }
        style.schedule(in: edits, after: .milliseconds(100), action: commit)
        // The focused text field is newer still. Its callback schedules a
        // replacement style commit while Save is already flushing drafts.
        text.set(in: edits, phase: .text) {
            inspectorColor = "#b8dcf5"
            style.schedule(in: edits, after: .milliseconds(100), action: commit)
        }
        edits.flush()
        let savedColor = engineColor
        #expect(savedColor == "#b8dcf5")
        #expect(commits == 1)
        try await Task.sleep(for: .milliseconds(180))
        #expect(engineColor == savedColor)
        #expect(commits == 1)
        edits.flush()
        #expect(commits == 1)
    }

    @Test func ordinaryDebounceStillCoalescesEdits() async throws {
        let edits = PendingDocumentEdits()
        let style = PendingDocumentEdit()
        var saved = "old"
        style.schedule(in: edits, after: .milliseconds(50)) { saved = "first" }
        style.schedule(in: edits, after: .milliseconds(50)) { saved = "last" }
        #expect(saved == "old")
        try await Task.sleep(for: .milliseconds(100))
        #expect(saved == "last")
    }

    @Test func canceledOrReleasedViewsDoNotCommitAndNestedFlushIsSafe() {
        let edits = PendingDocumentEdits()
        let text = PendingDocumentEdit()
        let removed = PendingDocumentEdit()
        var released: PendingDocumentEdit? = PendingDocumentEdit()
        var commits = 0
        removed.set(in: edits, phase: .style) { commits += 100 }
        released?.set(in: edits, phase: .style) { commits += 1000 }
        released = nil
        text.set(in: edits, phase: .text) {
            removed.cancel()
            edits.flush()
            commits += 1
        }
        edits.flush()
        #expect(commits == 1)
    }
}
