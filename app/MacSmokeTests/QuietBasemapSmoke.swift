// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import XCTest
@testable import BetterCartography

extension Journey {
    func quietBasemap() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let source = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills/data").standardized
        func install(_ file: String, _ name: String, _ symbols: String) throws -> String {
            let layer = try engine.importVector(path: source.appending(path: "quiet-\(file).geojson").path, name: name)
            _ = try engine.setStyle(layerId: layer.id, json: #"{"rules":[{"name":"default","symbol":{"layers":[\#(symbols)]}}]}"#)
            return layer.id
        }
        let (land, streets, route, crossings, pageID, frameID) = try nativeEdit(document) {
            let land = try install("land", "Background Fills", ##"{"type":"fill","color":"#d3c4ac"}"##)
            let streets = try install("streets", "Minor Streets", ##"{"type":"stroke","width":1.4,"color":"#757c81"}"##)
            let route = try install("route", "Evacuation Routes", ##"""
                {"type":"stroke","width":5.5,"color":"#ffffff"},{"type":"stroke","width":3.3,"color":"#b23420"}
                """##)
            let crossings = try install("crossings", "Crossings", ##"""
                {"type":"marker","shape":"circle","size":9,"fill":"#11314b","stroke":{"width":1.4,"color":"#ffffff"}},
                {"type":"label","text":{"sql":"name"},"size":11,"color":"#11314b","halo":{"width":1,"color":"#ffffff"}}
                """##)
            _ = try engine.setLabelOverride(layerId: crossings, featureId: 0,
                labelOverride: .init(position: .init(x: -0.00255, y: -0.00165), rotationDeg: nil, hidden: false, text: nil))
            _ = try engine.setLabelOverride(layerId: crossings, featureId: 1,
                labelOverride: .init(position: .init(x: 0.00255, y: 0.00236), rotationDeg: nil, hidden: false, text: nil))
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Route","size_pt":[595.27559,841.88976]}"#))
            let pageID = try XCTUnwrap(page["id"]?.stringValue)
            let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
                specJson: #"{"name":"Main","at_pt":[36,48],"size_pt":[523,746],"center":[0,0],"scale_denominator":5500}"#))
            let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
            document.consumeNativeHistory()
            return (land, streets, route, crossings, pageID, frameID)
        }
        document.state.refresh(from: engine)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1100))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        try await pageProof(document, pageID: pageID, name: "quiet-proof-before")
        let revision = engine.revision(), snapshot = try engine.projectJson()
        let context = [streets, land], protected = [route, crossings]
        func styles(_ layers: [String]) throws -> [String] {
            try layers.map { try engine.getStyle(layerId: $0) }
        }
        func checkPins() throws {
            let pins = try engine.labelOverrides(layerId: crossings).sorted { $0.featureId < $1.featureId }
            XCTAssertEqual(pins.compactMap { $0.labelOverride.position?.x }, [-0.00255, 0.00255])
            XCTAssertEqual(pins.compactMap { $0.labelOverride.position?.y }, [-0.00165, 0.00236])
        }
        let before = try styles(context), fixed = try styles(protected)
        var script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"quiet-basemap"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")])
        ]
        for layer in context + protected {
            for tool in ["layer_style_get", "label_override_list"] {
                script.append(.init(steps: [.toolCall(name: tool, argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]))
            }
        }
        let proposal = ##"""
        {"title":"Quieter streets","rationale":"In every view, reduce minor streets from 1.4 to 0.75 pt and lighten the ground and streets. Check that the route remains clear at Mill Crossing and North Bridge.","base_revision":\##(revision),"steps":[
            {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(streets)","patch":[{"op":"replace","path":"/rules/0/symbol/layers/0/width","value":"0.75"},{"op":"replace","path":"/rules/0/symbol/layers/0/color","value":"\"#abaeaf\""}]}},
            {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(land)","patch":[{"op":"replace","path":"/rules/0/symbol/layers/0/color","value":"\"#f1ede7\""}]}}
        ]}
        """##
        script += [
            .init(steps: [.toolCall(name: "art_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"art.frame_override.list"}"#)]),
            .init(steps: [.toolCall(name: "art_frame_override_list", argumentsJSON: #"{"art_id":"\#(frameID)"}"#)]),
            .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)])
        ]
        let goal = "Keep the evacuation routes exactly as drawn. Push minor streets and background fills back, but leave Mill Crossing and North Bridge easy to find."
        for discard in [true, false] {
            try await reviewStyle(goal, skill: "quiet-basemap", script: script, targets: Set(context),
                                  document: document, controller: controller, window: window,
                                  captureName: discard ? "quiet-discard" : "quiet-basemap")
            if discard {
                await document.proposalModel.discard()
                XCTAssertFalse(document.proposalModel.hasProposal)
                XCTAssertEqual(engine.revision(), revision)
                XCTAssertEqual(try engine.projectJson(), snapshot)
            }
        }
        try await nativeAsyncEdit(document) { await document.proposalModel.apply() }
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertTrue(try engine.getStyle(layerId: streets).lowercased().contains("#abaeaf"))
        XCTAssertTrue(try engine.getStyle(layerId: land).lowercased().contains("#f1ede7"))
        XCTAssertEqual(try styles(protected), fixed)
        try checkPins()
        try await pageProof(document, pageID: pageID, name: "quiet-proof-after")
        document.undoManager?.undo()
        try await wait("Undo quiet background") { engine.revision() == revision + 2 }
        XCTAssertEqual(try styles(context), before)
        XCTAssertEqual(try styles(protected), fixed)
        try checkPins()
    }
}
