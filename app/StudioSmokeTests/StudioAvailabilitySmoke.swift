// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioAvailability() async throws {
        let ui = try await openRiversForAsk()
        let (doc, host, window, output) = (ui.document, ui.controller, ui.window, ui.output)
        let selection = doc.state.selectedLayerIDs
        let draft = "Give Rivers more weight without changing labels."
        doc.chatModel.composer = draft
        let ask = host.composerPresentation
        for _ in 0..<50 where ask.profile == .checking { try await ui.settle() }
        let status = try XCTUnwrap(ask.profile)
        XCTAssertFalse(status.available)
        XCTAssertNil(status.name)
        XCTAssertFalse(ask.allowsRequest(doc.chatModel))
        XCTAssertFalse(doc.chatModel.busy)
        try await ui.capture("no-profile")
        XCTAssertTrue(host.switchStudio(to: .drawing))
        XCTAssertTrue(host.switchStudio(to: .workbench))
        try await ui.settle()
        for _ in 0..<50 where ask.profile == .checking { try await ui.settle() }
        XCTAssertTrue(ask.isPresented)
        XCTAssertEqual(ask.profile, status)
        XCTAssertEqual(doc.chatModel.composer, draft)
        let settings = AgentChatSettingsWindowController()
        settings.present()
        defer { settings.close() }
        func capture(_ controller: NSWindowController, _ name: String) async throws {
            let surface = try XCTUnwrap(controller.window)
            surface.makeKeyAndOrderFront(nil)
            try await ui.settle()
            let image = try await StudioWindowCapture.capture(surface)
            let bytes = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try bytes.write(to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        try await capture(settings, "settings")
        let models = ModelManagerWindowController()
        models.present()
        defer { models.close() }
        for _ in 0..<50 where models.model.snapshot == nil && models.model.unavailable == nil { try await ui.settle() }
        let snapshot = try XCTUnwrap(models.model.snapshot)
        XCTAssertFalse(snapshot.profileChosen)
        XCTAssertTrue(models.model.live.isEmpty)
        try await capture(models, "models")
        models.close()
        settings.close()
        window.makeKeyAndOrderFront(nil)
        try await ui.settle()
        XCTAssertEqual(doc.chatModel.composer, draft)
        XCTAssertEqual(doc.state.selectedLayerIDs, selection)
        XCTAssertFalse(doc.chatModel.busy)
    }
}
