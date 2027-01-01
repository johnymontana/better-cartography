// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Stage a real change through the engine. The comparison has no model dependency.
    @MainActor
    func testStudioComparison() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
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
        let original = try doc.engine.projectJson(), revision = doc.engine.revision()
        let operation = "studio-width-" + UUID().uuidString.lowercased()
        let arguments: JSONValue = .object([
            "operation_id": .string(operation), "base_revision": .number(Double(revision)),
            "title": .string("Refine the river stroke"),
            "rationale": .string("Set Rivers to 1.2 pt. Keep the current ink."),
            "steps": .array([.object(["operation": .string("style.simple.set"),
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
        let visible = try XCTUnwrap(proposal.review)
        let width = try XCTUnwrap(proposal.shownChanges.first)
        XCTAssertEqual(width.after, "1.2 pt", width.id)
        proposal.showingAfter = false
        try await ui.settle()
        try await ui.capture("comparison-before")
        proposal.showingAfter = true
        try await ui.settle()
        try await ui.capture("comparison-after")
        proposal.hideCard()
        try await ui.settle()
        XCTAssertNil(proposal.image)
        XCTAssertFalse(proposal.interactionBounds.isEmpty)
        XCTAssertLessThan(proposal.interactionBounds.height, 80)
        XCTAssertFalse(host.acceptsAssistantProposalShortcut)
        host.applyAssistantProposal(nil)
        try await ui.settle()
        XCTAssertEqual(try doc.engine.projectJson(), original)
        XCTAssertEqual(doc.engine.revision(), revision)
        try await ui.capture("parked")
        proposal.showCard()
        await proposal.apply(review: visible)
        XCTAssertTrue(proposal.canApply)
        XCTAssertEqual(try doc.engine.projectJson(), original)
        try await ui.resize(800, 550)
        try await ui.settle()
        let surface = try XCTUnwrap(host.canvas?.assistantOverlay)
        let bounds = proposal.interactionBounds
        XCTAssertTrue(proposal.isCardVisible && !bounds.isEmpty,
                      "Card \(proposal.presentation) in \(bounds), host \(surface.frame), canvas \(String(describing: surface.superview?.bounds)), hidden \(surface.isHiddenOrHasHiddenAncestor)")
        XCTAssertTrue(surface.bounds.insetBy(dx: -1, dy: -1).contains(bounds),
                      "Review must fit the canvas after resize. \(bounds) in \(surface.bounds)")
        try await ui.capture("comparison-resume")
        await proposal.discard()
        XCTAssertEqual(try doc.engine.projectJson(), original)
    }
}
