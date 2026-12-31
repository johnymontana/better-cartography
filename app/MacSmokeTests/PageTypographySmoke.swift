// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    /// Keep the variant page, its locked credit and manual caption out
    /// of the visitor export and the single-page brief after reopening.
    func pageTypography() async throws {
        let document = try await BundledSampleLoader.makeDocument()
        defer { document.close() }
        XCTAssertEqual(Set(document.state.layers.map(\.name)), ["Relief", "Lakes", "Rivers", "Towns"])
        NSDocumentController.shared.addDocument(document)
        document.makeWindowControllers()
        let window = try XCTUnwrap(document.windowForSheet)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        let controller = try XCTUnwrap(window.windowController as? MapWindowController)
        controller.showLayout()
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        let engine = document.engine
        let sharedLayers = try XCTUnwrap(JSONValue.parse(engine.projectJson())["layers"])
        // Scripted setup and Apply may share an AppKit event. Close the
        // fixture's Undo group before staging either title treatment.
        let (page, frameID, originalFrame, title, caption) = try nativeEdit(document) {
            let page = try XCTUnwrap(layout.addPage(.a4, landscape: false))
            // Layout comparisons require a warning-free canvas. The canvas has no
            // prepared terrain and two river names do not fit at this scale. Set
            // up a vector proof with town names in this frame only.
            let frame = try JSONValue.parse(engine.artAddFrame(pageId: page.id,
                specJson: #"{"name":"Main","at_pt":[42,122],"size_pt":[510,594]}"#))
            let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
            let layers = try XCTUnwrap(layout.frameOverrides(frameID)?.layers)
            let relief = try XCTUnwrap(layers.first { $0.name == "Relief" && $0.kind == "terrain" })
            let rivers = try XCTUnwrap(layers.first { $0.name == "Rivers" && $0.frameLabels })
            _ = try engine.artFrameOverrideSet(artId: frameID, layerId: relief.layerID, overrideJson: #"{"visible":false}"#)
            _ = try engine.artFrameOverrideSet(artId: frameID, layerId: rivers.layerID, overrideJson: #"{"labels":false}"#)
            let proofLayers = try XCTUnwrap(layout.frameOverrides(frameID)?.layers)
            XCTAssertEqual(Set(proofLayers.filter(\.frameVisible).map(\.name)), ["Lakes", "Rivers", "Towns"])
            XCTAssertEqual(Set(proofLayers.filter(\.frameLabels).map(\.name)), ["Towns"])
            let originalFrame = try engine.artFrameGet(artId: frameID)
            func text(_ name: String, _ words: String, _ y: Int, _ size: Int) throws -> String {
                let spec = #"{"at_pt":[42,\#(y)],"name":"\#(name)","content":"\#(words)","font":{"family":"Helvetica","size_pt":\#(size)}}"#
                let result = try JSONValue.parse(engine.artAddText(pageId: page.id, specJson: spec))
                return try XCTUnwrap(result["node"]?["id"]?.stringValue)
            }
            let title = try text("Title", "Grand Teton National Park", 72, 24)
            let caption = try text("Caption", "Visitor guide", 97, 14)
            let credits = try text("Source", "Source · Better Cartography sample", 752, 10)
            _ = try engine.artSetLocked(artId: credits, locked: true)
            document.consumeNativeHistory()
            document.state.refresh(from: engine)
            return (page, frameID, originalFrame, title, caption)
        }
        let model = document.proposalModel
        func compare(_ variant: String, capture: String? = nil) async throws {
            layout.setSelection([title])
            XCTAssertEqual(document.state.selectedArtIDs, [title])
            controller.showInspector(tab: .assistant)
            var script: [FakeTurn] = []
            func call(_ name: String, _ json: String = "{}") {
                script.append(.init(steps: [.toolCall(name: name, argumentsJSON: json)]))
            }
            call("read_skill", #"{"id":"page-typography"}"#)
            call("page_tree_list")
            call("art_tree_list", #"{"page_id":"\#(page.id)"}"#)
            // Read both text records while the title comparison offers
            // art.text.get. Switching to host selection reranks these slots.
            let targets = [caption, title].map { #"{"art_id":"\#($0)"}"# }
            for target in targets { call("art_text_get", target) }
            call("switch_phase", #"{"phase":"control","reason":"host.selection.get"}"#)
            call("host_selection_get")
            call("switch_phase", #"{"phase":"output","reason":"art.text_layout.get"}"#)
            for target in targets { call("art_text_layout_get", target) }
            call("switch_phase", #"{"phase":"output","reason":"art.font_report.get"}"#)
            call("art_font_report_get")
            call("agent_proposal_begin", """
            {"title":"Visitor guide title","rationale":"Compare a restrained 28 pt title with a bolder 32 pt heading. Both retain the caption, credits and frame. Check at A4 trim.",
             "base_revision":\(engine.revision()),
             "steps":[{"operation":"art.text.set","arguments":{"art_id":"\(title)","font":{"size_pt":28}}}],
             "alternative_steps":[{"operation":"art.text.set","arguments":{"art_id":"\(title)","font":{"size_pt":32,"weight":700}}}]}
            """)
            try await reviewLayout("Try two title treatments without moving the map", skill: "page-typography",
                script: script, targets: ["art:" + title], document: document, controller: controller, window: window,
                variant: variant, captureName: capture)
            XCTAssertTrue(model.comparesVariants)
        }

        // A manual caption edit while the old card is visible invalidates
        // that approval. Even Discard must keep the user's change.
        try await compare("B")
        try nativeEdit(document) {
            _ = try engine.artTextSet(artId: caption, patchJson: #"{"content":"Visitor guide · Lakes and rivers"}"#)
            document.consumeNativeHistory()
        }
        let revised = try engine.artList(pageId: page.id), revision = engine.revision()
        await model.apply()
        try await wait("Stale title comparison") { !model.isBusy }
        XCTAssertEqual(engine.revision(), revision)
        await model.discard()
        XCTAssertEqual(try engine.artList(pageId: page.id), revised)
        for (variant, size) in [("A", 28.0), ("B", 32.0)] {
            try await compare(variant, capture: variant == "B" ? "page-typography" : nil)
            let before = engine.revision()
            await model.apply()
            let applied = try XCTUnwrap(model.hasAppliedCard ? model.record : nil, model.message ?? "Title was not applied")
            XCTAssertEqual(applied.chosenVariant, variant)
            XCTAssertEqual(engine.revision(), before + 1)
            XCTAssertEqual(try engine.artFrameGet(artId: frameID), originalFrame)
            XCTAssertEqual(try JSONValue.parse(engine.projectJson())["layers"], sharedLayers)
            let record = try JSONValue.parse(engine.artTextGet(artId: title))
            XCTAssertEqual(record["node"]?["kind"]?["font"]?["size_pt"]?.doubleValue, size)
            XCTAssertEqual(record["node"]?["kind"]?["content"], .string("Grand Teton National Park"))
            XCTAssertEqual(record["layout"]?["overset"], .bool(false))
            XCTAssertEqual(record["layout"]?["substituted"], .bool(false))
            let fonts = try XCTUnwrap(JSONValue.parse(engine.fontsReport())["fonts"]?.arrayValue)
            XCTAssertFalse(fonts.isEmpty)
            XCTAssertTrue(fonts.allSatisfy { $0["missing_glyphs"] == .integer(0) && $0["substituted"] == .bool(false) })
            let pageID = page.id
            let proof = evidence.appending(path: "page-typography-\(variant).png")
            _ = try await Task.detached {
                let job = try engine.preparePageExport(pageId: pageID, svg: false, dpi: 144, includeBleed: false, svgUnit: .mm)
                return try job.run(path: proof.path, listener: nil)
            }.value
            let image = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: proof)))
            XCTAssertEqual(Double(image.pixelsWide), page.width * 2, accuracy: 1)
            XCTAssertEqual(Double(image.pixelsHigh), page.height * 2, accuracy: 1)
            let undo = try XCTUnwrap(document.undoManager)
            XCTAssertEqual(undo.groupingLevel, 0)
            XCTAssertTrue(undo.canUndo)
            undo.undo()
            try await wait("Undo title treatment \(variant)") { engine.revision() == before + 2 }
            XCTAssertEqual(try engine.artList(pageId: page.id), revised)
            XCTAssertEqual(try JSONValue.parse(engine.projectJson())["layers"], sharedLayers)
        }
        XCTAssertTrue(controller.leaveLayout())
    }
}
