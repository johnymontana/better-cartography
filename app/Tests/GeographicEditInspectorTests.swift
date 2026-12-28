// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct GeographicEditInspectorTests {
    @Test func forkAndMoveNeedReviewAndKeepTheSource() async throws {
        let input = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: input) }
        let source = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"a"},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#
        try source.write(to: input, atomically: true, encoding: .utf8)
        let document = MapDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        func group<T>(_ edit: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return edit()
        }
        group { document.importFile(at: input) }
        let sourceID = try #require(document.state.layers.first?.id)
        document.state.selectedLayerIDs = [sourceID]
        let model = GeographicEditModel(document: document)
        await model.load()?.value
        #expect(model.isFork)
        #expect(model.fields.contains("code"))
        model.draft.key = "code"
        let revision = document.engine.revision()
        let pending = model.preview()
        model.discard()
        await pending?.value
        #expect(model.review == nil)
        let discarded = group { model.apply() }
        #expect(!discarded)
        #expect(document.engine.revision() == revision)
        await model.preview()?.value
        model.draft.key = "code"
        #expect(model.review != nil)
        let forked = group { model.apply() }
        try #require(forked)
        #expect(model.layerID != sourceID)
        await model.load()?.value
        let first = try #require(model.inspection?.features.first)
        #expect(first.sources == ["a"])
        #expect(model.draft.id == first.id)
        model.draft.x = "3"
        model.draft.y = "4"
        await model.preview()?.value
        #expect(model.review != nil)
        model.draft.x = "5"
        #expect(model.review == nil)
        await model.preview()?.value
        let moved = group { model.apply() }
        try #require(moved)
        await model.load()?.value
        #expect(model.inspection?.features.first?.id == first.id)
        #expect(model.inspection?.differences.isEmpty == true)
        #expect(undo.undoActionName == "Edit Local Features")
        undo.undo()
        await model.load()?.value
        #expect(model.inspection?.features.first?.id == first.id)
        #expect(try String(contentsOf: input, encoding: .utf8) == source)
    }

    @Test func aDraftPreservesLiteralAttributeNamesAndExplicitNulls() throws {
        var draft = GeographicDraft()
        draft.action = .attributes
        draft.id = "example"
        draft.values["field_name"] = "O'Brian"
        draft.nulls.insert("Postal Code")
        let text = try draft.payload(revision: 9, fork: false)
        #expect(text.contains(#""field_name":"O'Brian""#))
        #expect(text.contains(#""Postal Code":null"#))
        draft.action = .move
        draft.x = "nan"
        draft.y = "1"
        #expect(throws: (any Error).self) { _ = try draft.payload(revision: 9, fork: false) }
    }
}
