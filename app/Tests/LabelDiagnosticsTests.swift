// Better Cartography — proprietary, see app/LICENSE.
import AppKit
@testable import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct LabelDiagnosticsTests {
    @Test func namesAreQuotedIdentifiersAndBlankChoicesAreSkipped() {
        let sql = LabelNameFallback.sql(["Name", "", "fr\"ançais"])
        #expect(sql == #"COALESCE(NULLIF(TRIM(CAST("Name" AS VARCHAR)), ''), NULLIF(TRIM(CAST("fr""ançais" AS VARCHAR)), ''))"#)
    }

    @Test func reviewSelectsOnlyTheHiddenFeatureAndResetIsOneGuardedUndo() throws {
        let scope = try #require(ConversationFixtureScope.current)
        let directory = FileManager.default.temporaryDirectory.appending(path: "LabelReview-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        scope.own(directory)
        let source = directory.appending(path: "labels.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"École"},"geometry":{"type":"Point","coordinates":[10,20]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        func edit<T>(_ body: () throws -> T) rethrows -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return try body()
        }
        edit { document.importFile(at: source) }
        let id = try #require(engine.listLayers().first).id
        let table = try engine.queryTable(layerId: id, query: TableQuery(offset: 0, limit: 5, sort: nil, filter: nil))
        let feature = try #require(table.rows.first).featureId
        let changed = edit {
            document.performEngineEdit("Prepare trail labels", onError: { Issue.record($0) }) { engine in
                _ = try engine.setCrs(crs: "EPSG:4326")
                _ = try engine.setStyle(layerId: id, json: #"{"rules":[{"name":"Road","symbol":{"layers":[{"type":"label","shield":"road","text":{"sql":"name"}}]}}]}"#)
                try engine.setViewExtent(extent: ViewExtent(minX: 0, minY: 0, maxX: 100, maxY: 75))
                return try engine.setLabelOverride(layerId: id, featureId: feature, labelOverride:
                    LabelOverride(position: nil, rotationDeg: nil, hidden: true, text: nil))
            }
        }
        try #require(changed)
        // Hostless tests have no Metal canvas. Read the same placement type
        // from the revision-bound CPU/Final preview through the real adapter.
        #expect(throws: (any Error).self) { try LabelReview.capture(engine) }
        let control = try engine.beginAgentRun(documentId: engine.documentId())
        defer { control.stop() }
        func invoke(_ operation: String, _ arguments: JSONValue) throws -> Outcome {
            Outcome.decode(try engine.invokeAgentControlled(control: control, operationId: operation,
                argumentsJson: arguments.jsonText, expectedRevision: engine.revision(), idempotencyKey: nil))
        }
        guard case let .success(_, preview, _) = try invoke("label.preview.render", .object([
            "width": .number(640), "height": .number(480)
        ])) else { Issue.record("Missing preview"); return }
        let previewID = try #require(preview["preview"]?["preview_id"]?.stringValue)
        guard case let .success(_, diagnostics, _) = try invoke("label.placed.list", .object([
            "preview_id": .string(previewID)
        ])) else { Issue.record("Missing placement report"); return }
        let placement = try #require(diagnostics["placement"])
        let review = LabelReview(revision: engine.revision(), report: try CanvasLabelReport.decode(placement.jsonText))
        let row = try #require(review.report.decisions.first)
        #expect(row.state == "hidden" && row.featureId == feature)
        #expect(review.perform(.select, row: row, document: document) { Issue.record($0) })
        #expect(document.state.selectedFeatureIDs == [feature])
        #expect(document.state.selectedLabel == SelectedLabel(layerID: id, featureID: feature))
        let reset = edit { review.perform(.reset, row: row, document: document) { Issue.record($0) } }
        try #require(reset)
        #expect(try engine.labelOverrides(layerId: id).isEmpty)
        #expect(undo.undoActionName == "Reset Label")
        undo.undo()
        #expect(try engine.labelOverrides(layerId: id).first?.labelOverride.hidden == true)
        var stale = false
        #expect(!review.perform(.reset, row: row, document: document) { _ in stale = true })
        #expect(stale)
        undo.redo()
        #expect(try engine.labelOverrides(layerId: id).isEmpty)
    }
}
