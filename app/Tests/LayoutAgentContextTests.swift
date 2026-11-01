// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// The Layout workspace in the assistant's context (#911): the page it shows
/// and a text node's selected characters reach the engine as host context
/// beside the selected page items, and the project card the assistant reads
/// names the selected title by its id.
@MainActor @Suite(.serialized)
struct LayoutAgentContextTests {
    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let page: LayoutPageSummary
    }

    private func fixture(_ name: String) throws -> Fixture {
        let document = MapDocument()
        let defaults = try #require(UserDefaults(suiteName: "911-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        let page = try #require(model.addPage(.a4, landscape: false))
        return Fixture(document: document, model: model, page: page)
    }

    private func object(_ json: String) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    }

    /// A text titled "Title" reading "Larkspur Range"; its id.
    private func title(_ f: Fixture) throws -> String {
        let spec = #"{"name":"Title","at_pt":[40,60],"content":"Larkspur Range","font":{"family":"Helvetica","size_pt":24}}"#
        var id: String?
        #expect(f.document.performEngineEdit("Add Text") { engine in
            let record = try engine.artAddText(pageId: f.page.id, specJson: spec)
            id = (try JSONSerialization.jsonObject(with: Data(record.utf8)) as? [String: Any])
                .flatMap { $0["node"] as? [String: Any] }?["id"] as? String
            return true
        })
        return try #require(id)
    }

    @Test func theShownPageIsTheActivePageOnlyWhileTheLayoutIsShown() throws {
        let f = try fixture("active")
        defer { f.document.close() }
        #expect(f.document.state.activePageID == nil, "not shown yet")
        f.model.isShown = true
        #expect(f.document.state.activePageID == f.page.id)
        let second = try #require(f.model.addPage(.a5, landscape: true))
        #expect(f.document.state.activePageID == second.id, "adding a page selects it")
        f.model.select(f.page.id)
        #expect(f.document.state.activePageID == f.page.id)
        f.model.isShown = false
        #expect(f.document.state.activePageID == nil, "another workspace shows no page")
    }

    @Test func thePayloadCarriesThePageAndTextRangeAndDecodesWithoutThem() throws {
        let range = HostContextPayload.TextRange(artID: "t", start: 0, end: 8)
        let payload = HostContextPayload(
            documentID: "d", revision: 3, selectedLayerIDs: [], selectedFeatureIDs: [], selectedLabelIDs: [],
            selectedArtIDs: ["t"], activePageID: "p", selectedTextRange: range,
            viewExtent: .init(minX: 0, minY: 0, maxX: 1, maxY: 1), canvasSize: [800, 600])
        let json = try object(try payload.json())
        #expect(json["active_page_id"] as? String == "p")
        let written = try #require(json["selected_text_range"] as? [String: Any])
        #expect(written["art_id"] as? String == "t" && written["start"] as? Int == 0 && written["end"] as? Int == 8)
        #expect(try JSONDecoder().decode(HostContextPayload.self, from: Data(try payload.json().utf8)) == payload)

        // The page shown is a view fact: opting out of the selection keeps it
        // and drops the range with the items.
        let detached = payload.withoutSelection()
        #expect(detached.activePageID == "p")
        #expect(detached.selectedTextRange == nil && detached.selectedArtIDs.isEmpty)

        // Absent keys (an older engine, nothing shown) read as none, and none
        // is not written.
        let older = #"{"document_id":"d","revision":3,"selected_layer_ids":[],"selected_feature_ids":[],"selected_label_ids":[],"view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"canvas_size":[800,600]}"#
        let read = try JSONDecoder().decode(HostContextPayload.self, from: Data(older.utf8))
        #expect(read.activePageID == nil && read.selectedTextRange == nil)
        let rewritten = try object(try read.json())
        #expect(rewritten["active_page_id"] == nil && rewritten["selected_text_range"] == nil)
    }

    @Test func thePushedCardNamesTheSelectedTitleByID() async throws {
        let f = try fixture("card")
        defer { f.document.close() }
        let id = try title(f)
        let state = f.document.state
        let engine = f.document.engine
        f.model.isShown = true
        state.selectedArtIDs = [id]
        state.selectedTextRange = .init(artID: id, start: 0, end: 8)
        let payload = HostContextSync.payload(state: state, engine: engine)
        #expect(payload.activePageID == f.page.id)
        #expect(payload.selectedTextRange?.artID == id)

        let sync = HostContextSync(state: state, engine: engine)
        #expect(try await sync.push(payload))
        let stored = try #require(engine.hostContextJson())
        #expect(try JSONDecoder().decode(HostContextPayload.self, from: Data(stored.utf8)) == payload)

        // What the assistant reads for "what is selected?".
        let card = try object(engine.projectCardJson(maxChars: 4000))
        let text = try #require(card["text"] as? String)
        #expect(text.contains("## Page\nactive page"), "\(text)")
        #expect(text.contains("- text Title (\(id)), text range 0..8 \"Larkspur\""), "\(text)")
        let outcome = try object(try engine.invoke(operationId: "host.selection.get", argumentsJson: "{}",
                                                   expectedRevision: nil, idempotencyKey: nil))
        let result = try #require(outcome["result"] as? [String: Any])
        #expect(result["selected_art_ids"] as? [String] == [id])
        #expect(result["active_page_id"] as? String == f.page.id)
    }
}
