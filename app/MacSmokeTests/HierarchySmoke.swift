// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func visualHierarchy(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine
        func id(_ name: String) throws -> String { try XCTUnwrap(document.state.layers.first { $0.name == name }).id }
        let rivers = try id("Rivers"), lakes = try id("Lakes"), towns = try id("Towns"), relief = try id("Relief")
        let pin = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.labelOverride.position != nil })
        // The fixture lock is an explicit human setup action, outside both conversations.
        try nativeEdit(document) {
            XCTAssertTrue(try engine.setLayerLocked(id: relief, locked: true))
            document.consumeNativeHistory()
        }
        document.state.refresh(from: engine)
        let revision = engine.revision(), before = try engine.projectJson()
        let riverStyle = try engine.getStyle(layerId: rivers), townStyle = try engine.getStyle(layerId: towns)
        let originalOpacity = try XCTUnwrap(engine.listLayers().first { $0.id == lakes }).opacity
        let model = document.proposalModel
        for grouped in [false, true] {
            let goal = grouped ? "Make Rivers the first thing I see and lower Lakes opacity to 82%, but retain the mountains"
                               : "Make the rivers the first thing I see, but retain the mountains"
            let lakeStep = grouped ? #",{"operation":"layer.opacity.set","arguments":{"layer_id":"\#(lakes)","opacity":0.82}}"# : ""
            let rationale = "Rivers \(rivers) from 0.8 to 1.3 pt, with a darker blue." +
                (grouped ? " Lakes \(lakes) to 82% opacity." : "") + " Review names and mountain detail at both sizes."
            let proposal = ##"""
            {"title":"Rivers first","rationale":"\##(rationale)","base_revision":\##(revision),"steps":[
                {"operation":"style.simple.set","arguments":{"layer_id":"\##(rivers)","width":1.3,"stroke":"#09577f"}}\##(lakeStep)]}
            """##
            var script: [FakeTurn] = [
                .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"visual-hierarchy"}"#)]),
                .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")])
            ]
            for layer in [rivers, lakes, towns] {
                script.append(.init(steps: [.toolCall(name: "layer_style_get", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]))
            }
            script += [
                .init(steps: [.toolCall(name: "style_simple_get", argumentsJSON: #"{"layer_id":"\#(rivers)"}"#)]),
                .init(steps: [.toolCall(name: "label_override_list", argumentsJSON: #"{"layer_id":"\#(towns)"}"#)]),
                .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"terrain","reason":"terrain.layer.get"}"#)]),
                .init(steps: [.toolCall(name: "terrain_layer_get", argumentsJSON: #"{"layer_id":"\#(relief)"}"#)]),
                .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)])
            ]
            try await reviewStyle(goal, skill: "visual-hierarchy", script: script,
                                  targets: grouped ? [rivers, lakes] : [rivers],
                                  document: document, controller: controller, window: window,
                                  captureName: grouped ? "visual-hierarchy-group" : "visual-hierarchy")
            if !grouped {
                let panel = NSHostingController(rootView: AgentMapScaleComparison(
                    before: try XCTUnwrap(model.beforeImage), after: try XCTUnwrap(model.afterImage), targets: [rivers]))
                let proof = NSWindow(contentViewController: panel)
                proof.isReleasedWhenClosed = false
                proof.setContentSize(panel.view.fittingSize)
                proof.makeKeyAndOrderFront(nil)
                try await Task.sleep(for: .milliseconds(300))
                try capture(proof, "visual-hierarchy-small")
                proof.close()
                window.makeKeyAndOrderFront(nil)
                await model.discard()
                XCTAssertFalse(model.hasProposal)
                XCTAssertEqual(try engine.projectJson(), before)
                XCTAssertEqual(engine.revision(), revision)
            }
        }
        try log("Grouped hierarchy targets · Rivers \(rivers), Lakes \(lakes). Relief \(relief) remains locked.")
        try await nativeAsyncEdit(document) { await model.apply() }
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertEqual(try engine.simpleStyle(layerId: rivers)?.strokeWidth, 1.3)
        XCTAssertEqual(try XCTUnwrap(engine.listLayers().first { $0.id == lakes }).opacity, 0.82, accuracy: 0.001)
        XCTAssertEqual(try engine.getStyle(layerId: towns), townStyle)
        XCTAssertTrue(try XCTUnwrap(engine.listLayers().first { $0.id == relief }).locked)
        let current = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.featureId == pin.featureId })
        XCTAssertEqual(current.labelOverride.position?.x, pin.labelOverride.position?.x)
        XCTAssertEqual(current.labelOverride.position?.y, pin.labelOverride.position?.y)
        document.undoManager?.undo()
        try await wait("Undo visual hierarchy") { engine.revision() == revision + 2 }
        XCTAssertEqual(try engine.getStyle(layerId: rivers), riverStyle)
        XCTAssertEqual(try XCTUnwrap(engine.listLayers().first { $0.id == lakes }).opacity, originalOpacity)
        try nativeEdit(document) {
            XCTAssertTrue(try engine.setLayerLocked(id: relief, locked: false))
            document.consumeNativeHistory()
        }
        document.state.refresh(from: engine)
        controller.showStyle(nil)
    }
}
