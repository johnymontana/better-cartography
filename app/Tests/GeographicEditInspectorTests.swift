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
        #expect(model.draft.action == .adjust)
        let path = try #require(model.inspection?.surface?.paths.first)
        let location = try #require(path.points.first)
        let start = CGPoint(x: location[0], y: location[1])
        let beforeDrag = document.engine.revision()
        model.draft.drag = .init(start: start, end: CGPoint(x: start.x + 10, y: start.y))
        await model.preview()?.value
        #expect(model.adjustment?.affected == [first.id])
        #expect(document.engine.revision() == beforeDrag)
        model.discard()
        #expect(model.adjustment == nil)
        #expect(!model.apply())
        model.draft.drag = nil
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

    @Test func reviewingAConflictKeepsDatabaseKeyIdentity() throws {
        var draft = GeographicDraft()
        draft.action = .resolve
        draft.sourceKey = "caf\u{00e9}"
        let before = draft
        draft.sourceKey = "cafe\u{0301}"
        #expect(before.sourceKey == draft.sourceKey)
        #expect(before != draft)
        #expect(draft.sourceKeyBytes == Data("cafe\u{0301}".utf8))
        let payload = try draft.payload(revision: 12, fork: false)
        let object = try JSONSerialization.jsonObject(with: Data(payload.utf8)) as? [String: Any]
        let edit = try #require(object?["edit"] as? [String: String])
        let key = try #require(edit["key"])
        #expect(Data(key.utf8) == draft.sourceKeyBytes)
    }

    @Test func adjustmentAndResolutionAreStructuredRequests() throws {
        var draft = GeographicDraft()
        draft.action = .adjust
        draft.id = "west"
        draft.neighbor = "east"
        draft.snap = "both"
        draft.snapUnit = "ground_metres"
        draft.target = "north"
        draft.tolerance = "0.25"
        draft.vertex = 3
        draft.x = "10"
        draft.y = "4"
        let request = try draft.payload(revision: 12, fork: false)
        #expect(request.contains(#""kind":"coordinate""#))
        #expect(request.contains(#""neighbor":"east""#))
        #expect(request.contains(#""targets":["north"]"#))
        #expect(request.contains(#""unit":"ground_metres""#))
        #expect(request.contains(#""tolerance":0.25"#))
        draft.action = .resolve
        draft.sourceKey = "west"
        draft.choice = "use_incoming"
        let decision = try draft.payload(revision: 12, fork: false)
        #expect(decision.contains(#""choice":"use_incoming""#))
        #expect(!decision.contains("neighbor"))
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
