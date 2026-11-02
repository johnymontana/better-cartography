// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct ArtworkAppearanceInspectorTests {
    @Test func opacityEditPreservesExistingInkAndGlobalLink() throws {
        let json = ##"{"id":"slot","kind":{"type":"fill"},"paint":{"type":"solid","color":"#123456","swatch":"brand"}}"##
        let slot = try JSONDecoder().decode(ArtworkAppearanceRecord.Slot.self, from: Data(json.utf8))
        var draft = ArtworkSlotDraft(slot: slot)
        draft.opacity = "0.5"
        let patch = try draft.patch(stroke: false)
        #expect(patch["opacity"] as? Double == 0.5)
        #expect(patch["paint"] == nil)
        draft.color = "#fedcba"
        #expect(try draft.patch(stroke: false)["paint"] as? String == "#fedcba")
        draft.opacity = "nan"
        #expect(throws: (any Error).self) { try draft.patch(stroke: false) }
    }

    @Test func gradientHandlesUsePageCoordinatesAndOneDocumentUndo() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        var body = ""
        manager.beginUndoGrouping()
        let added = document.performEngineEdit("Add Rectangle") { engine in
            body = try engine.artAddRect(pageId: page.id, specJson: ##"{"at_pt":[10,20],"size_pt":[80,40],"fill":"#334455"}"##)
            return true
        }
        manager.endUndoGrouping()
        try #require(added)
        let art = try JSONDecoder().decode(LayoutArtItem.self, from: Data(body.utf8))
        func inspect() throws -> ArtworkAppearanceRecord {
            try JSONDecoder().decode(ArtworkAppearanceRecord.self, from: Data(document.engine.artAppearanceGet(artId: art.id).utf8))
        }
        let first = try #require(inspect().slots.first)
        let owner = document.engine.documentLifecycleControl()
        var refused: Error?
        func apply(_ edit: [String: Any], revision: UInt64) -> Bool {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return document.applyArtworkAppearanceEdit(edit, label: "Change Appearance", artID: art.id,
                                                      revision: revision, owner: owner) { refused = $0 }
        }
        var draft = ArtworkSlotDraft(slot: first)
        draft.type = "linear"
        let set: [String: Any] = ["action": "set", "slot_id": first.id, "patch": try draft.patch(stroke: false)]
        let stamp = document.engine.revision()
        #expect(apply(set, revision: stamp))
        let handles = try #require(inspect().gradient_handles?.first)
        #expect(handles.start_pt == [10, 40] && handles.end_pt == [90, 40])
        let move: [String: Any] = ["action": "move_handle", "slot_id": first.id, "handle": "end", "page_pt": [50, 50]]
        #expect(!apply(move, revision: stamp))
        #expect(refused != nil)
        #expect(apply(move, revision: document.engine.revision()))
        #expect(try inspect().slots.first?.paint.end == [0.5, 0.75])
        manager.undo()
        #expect(try inspect().gradient_handles?.first?.end_pt == [90, 40])
        manager.redo()
        #expect(try inspect().gradient_handles?.first?.end_pt == [50, 50])
    }
}
