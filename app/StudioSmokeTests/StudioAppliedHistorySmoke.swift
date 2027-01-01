// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Stage a real change through the engine. The comparison has no model dependency.
    @MainActor
    func testStudioAppliedHistory() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        let history = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        defer {
            if history.groupingLevel > 0 { history.endUndoGrouping() }
            history.groupsByEvent = true
        }
        history.beginUndoGrouping()
        let source = try fixtureDirectory(in: output).appending(path: "WestFork.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"West Fork"},"geometry":{"type":"LineString","coordinates":[[0,0],[0.4,0.24],[0.64,0.6],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let river = try doc.engine.importVector(path: source.path, name: "Rivers")
        let layer = river.id
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -0.25, minY: -0.2, maxX: 1.25, maxY: 1.2))
        _ = try doc.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 20, g: 97, b: 177, a: 255), strokeWidth: 1))
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [layer]
        doc.consumeNativeHistory()
        history.endUndoGrouping()
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: layer, output: output)
        try await ui.resize(1200, 780)
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(35)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            if !ready() { throw CocoaError(.userCancelled) }
        }
        let revision = doc.engine.revision()
        let operation = "studio-width-" + UUID().uuidString.lowercased()
        let arguments: JSONValue = .object([
            "operation_id": .string(operation), "base_revision": .number(Double(revision)),
            "title": .string("Refine the river stroke"),
            "rationale": .string("Use 60% opacity and a 1.2 pt stroke."),
            "steps": .array([.object(["operation": .string("layer.opacity.set"),
                "arguments": .object(["layer_id": .string(layer), "opacity": .number(0.6)])]),
                .object(["operation": .string("style.simple.set"),
                "arguments": .object(["layer_id": .string(layer), "width": .number(1.2)])])])
        ])
        let outcome = Outcome.decode(try doc.engine.invoke(operationId: "agent.proposal.begin",
            argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
        XCTAssertEqual(outcome.tag, "success")
        let proposal = doc.proposalModel
        proposal.accept(.init(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                              arguments: arguments, expectedRevision: revision, outcome: outcome))
        try await wait { !proposal.isBusy }
        XCTAssertEqual(proposal.presentation, .comparing)
        XCTAssertTrue(proposal.canApply)
        history.groupsByEvent = true
        await proposal.apply()
        try await wait { proposal.hasAppliedCard && !proposal.isBusy }
        XCTAssertEqual(doc.inspectorHistory.rows.last?.operationID, operation)
        XCTAssertEqual(history.groupingLevel, 0, "after Apply")
        proposal.hideCard()
        history.groupsByEvent = false
        history.beginUndoGrouping()
        XCTAssertTrue(doc.performEngineEdit("Rename river") {
            try $0.renameLayer(id: layer, name: "West Fork")
        })
        history.endUndoGrouping()
        history.groupsByEvent = true
        XCTAssertEqual(history.groupingLevel, 0, "after Rename")
        host.showHistory(nil)
        try await ui.settle()
        try await ui.capture("receipt-history")
        proposal.showCard()
        try await wait { !proposal.isBusy && proposal.revertReview(rowID: 0) != nil }
        let groups = proposal.status?.groups(originalNames: proposal.originalNames)
        XCTAssertEqual(groups?.first?.name, "Rivers")
        XCTAssertEqual(groups?.first?.rows.count, 2)
        try await ui.settle()
        try await ui.capture("receipt-rows")
        await proposal.revert(rowID: 0)
        try await wait { !proposal.isBusy }
        XCTAssertEqual(doc.engine.listLayers().first?.opacity, 1)
        XCTAssertEqual(doc.engine.listLayers().first?.name, "West Fork")
        XCTAssertEqual(try doc.engine.simpleStyle(layerId: layer)?.strokeWidth, 1.2)
        XCTAssertEqual(history.undoActionName, "Assistant: Revert proposal change")
        try await ui.settle()
        try await ui.capture("receipt-compensated")
        XCTAssertEqual(history.groupingLevel, 0, "after Revert")
        let revisionAfterRevert = doc.engine.revision()
        history.undo()
        XCTAssertEqual(doc.engine.revision(), revisionAfterRevert + 1)
        try await ui.settle()
        XCTAssertEqual(doc.engine.listLayers().first?.opacity, 0.6)
        XCTAssertEqual(doc.engine.listLayers().first?.name, "West Fork")
        XCTAssertEqual(try doc.engine.simpleStyle(layerId: layer)?.strokeWidth, 1.2)
        try await ui.capture("receipt-undo")
    }
}
