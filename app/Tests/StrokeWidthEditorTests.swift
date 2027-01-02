// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct StrokeWidthEditorTests {
    @Test func suggestOnlyAnExactSharedNameFromTheEntireFilteredResult() {
        let columns = [ColumnInfo(name: "NAME", dataType: "VARCHAR")]
        let rows = ["Snake River", "Snake River", "Snake river"].enumerated().map { id, name in
            AttributeRow(TablePageRow(featureId: Int64(id), cells: [.text(name)]))
        }
        func name(_ count: Int, total: Int64, filter: Bool = true) -> String? {
            StrokeWidthEditor.sharedName(columns: columns, rows: Array(rows.prefix(count)), total: total, filtered: filter)
        }
        #expect(name(2, total: 2) == "Snake River")
        #expect(name(2, total: 3) == nil)
        #expect(name(3, total: 3) == nil)
        #expect(name(2, total: 2, filter: false) == nil)
        #expect(name(0, total: 0) == nil)
    }

    @Test func exactNameIdentityFollowsTheDatabase() {
        let a = StrokeWidthReview.Input(scope: .name, width: "1.2", name: "Café")
        let b = StrokeWidthReview.Input(scope: .name, width: "1.2", name: "Cafe\u{301}")
        #expect(a != b)
    }

    @Test func droppingOrChangingSelectionNeverBroadensScope() {
        var input = StrokeWidthReview.Input()
        input.scope = .selection
        input.width = "1.2"
        #expect(input.target(confirmed: []) == nil)
        #expect(input.target(confirmed: [22]) == .selection(ids: [22]))
        input.scope = .name
        input.name = "King's Creek"
        #expect(input.target(confirmed: [22]) == .byName(name: "King's Creek"))
        input.scope = .layer
        #expect(input.target(confirmed: [22]) == .layer)
    }

    @Test func onlyOneStrokeCanBeParkedForRecoloring() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let source = folder.appending(path: "Brook.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Burn"},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let layer = try doc.engine.importVector(path: source.path, name: "Brook").id
        _ = try doc.engine.setSimpleStyle(layerId: layer, style: .init(fill: nil, stroke: .init(r: 10, g: 90, b: 140, a: 255), strokeWidth: 0.8))
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [layer]
        let original = try doc.engine.styleRules(layerId: layer)
        let draft = StrokeWidthReview.Draft(incarnation: doc.engine.documentLifecycleControl().incarnationId(), layer: layer,
            generation: doc.state.sourceGeneration, style: original, rule: 0, pass: 0, input: .init(scope: .name, width: "1.2", name: "Burn"),
            matched: 1, total: 1, expression: "old")
        doc.state.parkedWidth = draft
        let backend = NativeAgentChatBackend(document: doc)
        #expect(backend.widthPreparation(for: "Preview a whole-layer width change on Brook") == nil)
        #expect(backend.widthPreparation(for: "Propose a new width expression for a different layer") == nil)
        let recheck = try #require(backend.widthPreparation(for: "Preview my parked stroke width"))
        let mismatchSQL = try #require(backend.widthPreparation(for: "Preview the reviewed width expression CASE WHEN other THEN 5 END"))
        await #expect(throws: EngineError.self) { try await mismatchSQL() }
        #expect(draft.width(in: original) == .constant(0.8))
        var style = original
        style.rules[0].layers += original.rules[0].layers
        #expect(draft.width(in: style) == nil)
        style.rules.removeAll()
        #expect(draft.width(in: style) == nil)
        style = original
        if case var .stroke(line) = style.rules[0].layers[0] {
            line.color = .constant(.init(r: 34, g: 78, b: 126, a: 255))
            style.rules[0].layers[0] = .stroke(stroke: line)
            #expect(draft.width(in: style) == .constant(0.8))
            line.width = .constant(0.6)
            style.rules[0].layers[0] = .stroke(stroke: line)
            #expect(draft.width(in: style) == nil)
        } else { Issue.record("Missing stroke") }
        let mismatch = try #require(draft.resume(in: doc, current: original, name: "Brook"))
        await mismatch.check()
        #expect(mismatch.preview == nil)
        #expect(mismatch.error?.contains("expression changed") == true)
        // A changed source can replace both matches with two different
        // identities and leave the count and predicate identical.
        doc.state.sourcesChanged()
        await #expect(throws: EngineError.self) { try await recheck() }
        #expect(draft.unavailable(in: doc.state) != nil)
        #expect(draft.resume(in: doc, current: original, name: "Brook") == nil)
        doc.state.parkedWidth = nil
        #expect(!mismatch.apply())
        #expect(draft.resume(in: doc, current: original, name: "Brook") == nil)
        #expect(try doc.engine.styleRules(layerId: layer) == original)
    }
}
