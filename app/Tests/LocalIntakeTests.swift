// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct LocalIntakeTests {
    private func source(in directory: URL) throws -> URL {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let path = directory.appendingPathComponent("Lookouts.csv")
        try "code,x,y\n0012,-114,46\n0020,-113,47\n".write(to: path, atomically: true, encoding: .utf8)
        return path
    }

    @Test func reviewedCoordinatesAndSourceSnapshotRoundTripThroughNativeUndo() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = try source(in: directory)
        let document = MapDocument()
        defer { document.close() }
        let model = LocalIntakeModel(document: document, input: file)
        model.scratch = directory
        let before = try document.engine.projectJson()
        await model.inspect()?.value
        #expect(model.availableFormats.contains(where: { $0.contains("source members") }))
        try #require(model.drafts.count == 1, "\(model.status)")
        #expect(model.drafts[0].table?.fields.map(\.name) == ["code", "x", "y"])
        model.drafts[0].mapping = .xy
        model.drafts[0].x = "x"; model.drafts[0].y = "y"
        await model.prepare()?.value
        #expect(!model.canApply && model.status.contains("source CRS"))
        model.drafts[0].assignedCRS = "EPSG:4326"
        await model.prepare()?.value
        try #require(model.canApply, "\(model.status)")
        #expect(model.reviewText.contains(where: { $0.contains("2 records") }))
        #expect(try document.engine.projectJson() == before)
        try FileManager.default.removeItem(at: file)
        model.add()
        let saved = try document.engine.localIntakeRecords()
        #expect(saved.contains("Lookouts.csv") && saved.contains("4326"))
        document.undoManager?.undo()
        #expect(try document.engine.localIntakeRecords() == "[]")
        document.undoManager?.redo()
        #expect(try document.engine.localIntakeRecords() == saved)
    }

    @Test func explicitHeaderAndDelimiterPreviewMatchesThePortableTable() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("Seasonal observations.csv")
        try "source;archive\nsite_id;season\n00007;1966\n00009;2024\n".write(to: file, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        let model = LocalIntakeModel(document: document, input: file)
        model.scratch = directory
        await model.inspect()?.value
        try #require(model.drafts.count == 1, "\(model.status)")
        model.drafts[0].rangeSettings.customDelimited = true
        model.drafts[0].rangeSettings.delimiter = "semicolon"
        model.drafts[0].rangeSettings.header = "2"
        await model.previewRange(model.drafts[0].id)?.value
        let preview = try #require(model.drafts[0].rangePreview, "\(model.status)")
        #expect(preview.sample.map(\.values) == [["00007", "1966"], ["00009", "2024"]])
        #expect(preview.table.fields.map(\.name) == ["site_id", "season"])
        await model.prepare()?.value
        try #require(model.canApply, "\(model.status)")
        model.add()
        let record = try document.engine.localIntakeRecords()
        let choices = try SavedJoinTable.decode(record)
        #expect(choices.count == 1)
        #expect(choices.first?.columns.map(\.name) == ["site_id","season"])
        #expect(record.contains("semicolon") && record.contains("header_row"))
    }

    @Test func cancelAndReplacedOwnerCannotPublishPreparedData() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = try source(in: directory)
        let document = MapDocument()
        defer { document.close() }
        let model = LocalIntakeModel(document: document, input: file)
        model.scratch = directory
        await model.inspect()?.value
        await model.prepare()?.value
        try #require(model.canApply, "\(model.status)")
        model.stop()
        #expect(!model.canApply && !document.isDocumentEdited)
        await model.inspect()?.value
        await model.prepare()?.value
        try #require(model.canApply, "\(model.status)")
        let original = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: original)
        let replacement = try document.engine.projectJson()
        model.add()
        #expect(try document.engine.projectJson() == replacement)
        #expect(!document.isDocumentEdited)
    }
}
