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
        var commits: [String] = []
        style.schedule(in: edits, after: .milliseconds(50)) {
            saved = "first"
            commits.append(saved)
        }
        style.schedule(in: edits, after: .milliseconds(50)) {
            saved = "last"
            commits.append(saved)
        }
        #expect(saved == "old")
        // The debounce task itself can start late on a busy runner. Observe its
        // actual callback within a bound instead of treating this task's wake-up
        // order as proof that the other task's delay has already elapsed.
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while commits.isEmpty, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(saved == "last")
        #expect(commits == ["last"])
        #expect(!edits.hasPendingEdits)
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
