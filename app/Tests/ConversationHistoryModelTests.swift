// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct ConversationHistoryModelTests {
    @MainActor
    final class FakeBackend: ConversationHistoryBackend {
        var rows: [ConversationHistoryRow]
        var retentionDays: Int?
        var parentHasHistory = false
        var failLoad: Error?
        var calls: [String] = []

        init(rows: [ConversationHistoryRow] = []) { self.rows = rows }

        func load() throws -> ConversationHistorySnapshot {
            if let failLoad { throw failLoad }
            return ConversationHistorySnapshot(rows: rows, documentBytes: 4096, totalBytes: 8192,
                                               retentionDays: retentionDays, parentHasHistory: parentHasHistory)
        }

        func remove(_ id: UUID) throws {
            calls.append("remove")
            rows.removeAll { $0.id == id }
        }

        func removeAll() throws {
            calls.append("removeAll")
            rows = []
            failLoad = nil  // the unreadable file is gone with the rest
        }

        func export(_ id: UUID?, to url: URL) throws { calls.append("export:\(id == nil ? "all" : "one")") }
        func exportDiagnostics(to url: URL) throws { calls.append("diagnostics") }

        func setRetention(days: Int?) throws {
            calls.append("retention:\(days.map(String.init) ?? "forever")")
            retentionDays = days
        }

        func importFromParent() async throws -> Int {
            calls.append("import")
            rows.append(ConversationHistoryModelTests.row("Imported"))
            return 1
        }
    }

    struct Unreadable: LocalizedError {
        var errorDescription: String? { "schema 99" }
    }

    static func row(_ title: String) -> ConversationHistoryRow {
        ConversationHistoryRow(id: UUID(), title: title, createdAt: Date(timeIntervalSince1970: 0),
                               updatedAt: Date(timeIntervalSince1970: 60), runCount: 2, bytes: 1024)
    }

    @Test func scopePreviewIsContentFreeAndCannotWidenWhenSelectionChanges() throws {
        let first = Self.row("Private account password=Example1234")
        let second = Self.row("Other private project")
        let backend = FakeBackend(rows: [first, second])
        let model = ConversationHistoryModel(backend: backend)
        let item = try #require(ConversationExportReview(scope: .selected(first.id), rows: model.rows))
        let diagnostic = try #require(ConversationExportReview(scope: .diagnostics, rows: model.rows))
        #expect(item.count == 1 && diagnostic.count == 2)
        for preview in [item, diagnostic] {
            let content = preview.title + preview.includes + preview.excludes
            #expect(!content.contains("Example1234") && !content.contains("Other private"))
        }
        #expect(backend.calls.isEmpty)
        backend.rows = [second]
        model.saveReviewed(item, to: URL(fileURLWithPath: "/tmp/never-written.json"))
        #expect(backend.calls.isEmpty && model.status?.contains("changed") == true)
        model.saveReviewed(diagnostic, to: URL(fileURLWithPath: "/tmp/never-written.jsonl"))
        #expect(backend.calls.isEmpty)
        let current = try #require(ConversationExportReview(scope: .selected(second.id), rows: model.rows))
        model.saveReviewed(current, to: URL(fileURLWithPath: "/tmp/mock-export.json"))
        #expect(backend.calls == ["export:one"])
    }

    @Test func deletingAllStatesWhatChangesAndWhatDoesNot() {
        #expect(ConversationHistoryModel.deleteAllConsequence
            == "Removes this map's conversation records from this Mac. The map, its file and its undo history are not changed. This can't be undone.")
        #expect(ConversationHistoryModel.deleteOneConsequence.contains("The map, its file and its undo history are not changed"))
        #expect(ConversationHistoryModel.diagnosticsConsequence.contains("no prompts"))
        #expect(ConversationHistoryModel.diagnosticsConsequence.contains("Nothing is sent anywhere"))
        #expect(ConversationHistoryModel.exportConsequence.contains("hidden reasoning is never stored"))
        #expect(ConversationHistoryModel.retentionConsequence(.days30).contains("30 days"))
        #expect(ConversationHistoryModel.retentionConsequence(.days30).contains("Maps are not changed"))
        // Retention runs at launch and daily, not only when a map's history opens.
        #expect(ConversationHistoryModel.retentionConsequence(.days30).contains("when the app starts and once a day"))
        #expect(ConversationHistoryModel.retentionConsequence(.forever) == "Conversations are kept until you delete them.")
    }

    @Test func importFromOriginalShowsOnlyWhenTheParentHasHistory() async {
        let backend = FakeBackend()
        let model = ConversationHistoryModel(backend: backend)
        #expect(!model.canImportFromParent)
        backend.parentHasHistory = true
        model.reload()
        #expect(model.canImportFromParent)
        await model.importFromParent().value
        #expect(backend.calls == ["import"])
        #expect(model.rows.map(\.title) == ["Imported"])
        #expect(model.status == "Imported 1 conversation.")
    }

    @Test func deleteAndRetentionGoToTheBackendAndReload() {
        let a = Self.row("A")
        let backend = FakeBackend(rows: [a, Self.row("B")])
        let model = ConversationHistoryModel(backend: backend)
        #expect(model.canDeleteAll)
        model.selection = a.id
        #expect(model.selectedRow == a)
        model.delete(a)
        #expect(model.rows.map(\.title) == ["B"])
        #expect(model.selection == nil)
        model.setRetention(.days90)
        #expect(model.retention == .days90)
        model.setRetention(.days90)
        model.deleteAll()
        #expect(model.rows.isEmpty)
        #expect(!model.canDeleteAll)
        model.export(nil, to: URL(fileURLWithPath: "/tmp/h.json"))
        model.exportDiagnostics(to: URL(fileURLWithPath: "/tmp/d.jsonl"))
        #expect(backend.calls == ["remove", "retention:90", "removeAll", "export:all", "diagnostics"])
    }

    @Test func diagnosticsReviewDistinguishesUnreadableFromEmpty() throws {
        let backend = FakeBackend()
        backend.failLoad = Unreadable()
        let model = ConversationHistoryModel(backend: backend)
        let item = try #require(model.reviewExport(.diagnostics))
        #expect(item.unreadable && item.includes.contains("unavailable"))
        #expect(model.reviewExport(.map) == nil)
        let url = URL(fileURLWithPath: "/tmp/mock-diagnostic.jsonl")
        model.saveReviewed(item, to: url)
        #expect(backend.calls == ["diagnostics"])
        backend.failLoad = nil
        model.saveReviewed(item, to: url)
        #expect(backend.calls == ["diagnostics"] && model.status?.contains("changed") == true)
    }

    @Test func anotherSheetMayHaveExtendedGlobalRetention() {
        let backend = FakeBackend()
        backend.retentionDays = 30
        let stale = ConversationHistoryModel(backend: backend)
        let other = ConversationHistoryModel(backend: backend)
        other.setRetention(.forever)
        #expect(stale.retention == .days30)
        #expect(stale.reviewRetention(.days90) == .confirm)
        #expect(stale.retention == .forever && backend.retentionDays == nil)
    }

    @Test func unreadableHistoryIsReportedAndTheMapIsUnaffected() {
        let backend = FakeBackend(rows: [Self.row("A")])
        backend.failLoad = Unreadable()
        let model = ConversationHistoryModel(backend: backend)
        #expect(model.rows.isEmpty)
        #expect(model.unavailable?.contains("schema 99") == true)
        #expect(model.unavailable?.contains("The map is not affected") == true)
        backend.failLoad = nil
        model.reload()
        #expect(model.unavailable == nil)
        #expect(model.rows.count == 1)
    }

    /// Delete All… is the reset for a history that cannot be read: it is offered,
    /// says the unreadable file goes, and removes it without loading it.
    @Test func unreadableHistoryCanStillBeDeleted() {
        let backend = FakeBackend(rows: [Self.row("A")])
        backend.failLoad = Unreadable()
        let model = ConversationHistoryModel(backend: backend)
        #expect(model.unavailable != nil)
        #expect(model.canDeleteAll)
        #expect(model.deleteAllConsequence == ConversationHistoryModel.deleteUnreadableConsequence)
        #expect(model.deleteAllConsequence.contains("unreadable conversation history file"))
        #expect(model.deleteAllConsequence.contains("The map, its file and its undo history are not changed"))
        model.deleteAll()
        #expect(backend.calls == ["removeAll"])
        #expect(model.unavailable == nil)
        #expect(model.rows.isEmpty)
        #expect(!model.canDeleteAll)
        #expect(model.deleteAllConsequence == ConversationHistoryModel.deleteAllConsequence)
    }

    @Test func retentionChoicesMapToDays() {
        #expect(HistoryRetentionChoice.allCases.map(\.days) == [nil, 30, 90])
        #expect(HistoryRetentionChoice(days: nil) == .forever)
        #expect(HistoryRetentionChoice(days: 90) == .days90)
    }
}
