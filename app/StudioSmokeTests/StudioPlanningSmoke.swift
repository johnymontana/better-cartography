// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPlanning() async throws {
        let ui = try await openRiversForAsk()
        let (doc, host) = (ui.document, ui.controller)
        let model = doc.chatModel
        func settle() async throws {
            for _ in 0..<70 where model.busy || model.loadingHistory { try await ui.settle() }
            try await ui.settle()
            XCTAssertFalse(model.busy)
            XCTAssertNil(model.unavailable)
        }
        try await settle()
        let before = doc.engine.revision()
        model.composer = "Make an A4 visitor PDF for families"
        XCTAssertTrue(host.composerPresentation.allowsRequest(model))
        model.submitComposer()
        try await settle()
        let first = try XCTUnwrap(model.mapBrief)
        XCTAssertEqual(first.context.layers.count, 2)
        var request = first.request
        request.medium = "A4 · PNG"
        model.updateBrief(request)
        let plan = try XCTUnwrap(model.mapBrief?.plan)
        XCTAssertEqual(plan.target, .rasterMap)
        let fetch = try XCTUnwrap(plan.steps.first { $0.id == .catalogProposal })
        XCTAssertEqual(plan.stop, .missing(.elevation))
        try await ui.capture("visitor")
        let popup = NSPopover()
        popup.contentViewController = NSHostingController(rootView:
            StudioPlanPanel(model: model, document: doc, returnToAsk: {}))
        let content = try XCTUnwrap(ui.window.contentView)
        popup.show(relativeTo: NSRect(x: 500, y: 130, width: 12, height: 12), of: content, preferredEdge: .maxY)
        try await ui.settle()
        let panel = try XCTUnwrap(popup.contentViewController?.view.window)
        let bitmap = try await StudioWindowCapture.capture(panel)
        let bytes = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        try bytes.write(to: ui.output.appending(path: "studio-plan-brief.png"), options: .withoutOverwriting)
        popup.close()
        model.toggleManualStep(fetch)
        host.showCatalog()
        try await ui.settle()
        XCTAssertTrue(host.isCatalogVisible)
        XCTAssertEqual(doc.engine.revision(), before)
        host.showMap()
        let lakes = try XCTUnwrap(doc.state.layers.first { $0.name == "Lakes" })
        XCTAssertTrue(doc.performEngineEdit("Hide Lakes") { engine in
            try engine.setLayerVisibility(id: lakes.id, visible: false)
            return true
        })
        let manual = try doc.engine.projectJson()
        host.askAssistant(nil)
        try await ui.settle()
        try await ui.capture("plan-changed")
        model.refreshBrief(plan.origin)
        try await settle()
        let updated = try XCTUnwrap(model.mapBrief)
        XCTAssertEqual(updated.originalEventID, first.originalEventID)
        XCTAssertEqual(updated.request, request)
        XCTAssertEqual(updated.manualSteps, [.catalogProposal])
        XCTAssertEqual(updated.context.layers.first { $0.id == lakes.id }?.visible, false)
        XCTAssertEqual(try doc.engine.projectJson(), manual)
        XCTAssertNil(model.workflow)
        try await ui.resize(800, 550)
        try await ui.capture("resume-plan")
    }
}
