// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// The bundled Tetons map is a protected template. Edit its private
    /// untitled copy, then open the independently keyed Save To package.
    @MainActor
    func testStudioTerrainScenes() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        try await sample.resize(1100, 720)

        func showScenes(_ host: MapWindowController) throws -> StudioSceneModel {
            host.layoutPreferenceChanged(enabled: false)
            let menu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: "View")?.submenu)
            menu.update()
            let item = try XCTUnwrap(menu.item(withTitle: "3D Scenes"))
            let action = try XCTUnwrap(item.action)
            XCTAssertTrue(item.isEnabled)
            XCTAssertTrue(NSApp.sendAction(action, to: item.target, from: item))
            XCTAssertTrue(host.isSceneVisible && !host.isLayoutAvailable)
            XCTAssertEqual(host.studio.mode, .workbench)
            XCTAssertFalse(host.hasMapCommandTarget || host.canExportMapOrPages)
            return try XCTUnwrap(host.sceneModel)
        }

        let model = try showScenes(sample.controller)
        XCTAssertTrue(model.scenes.isEmpty)
        XCTAssertEqual(document.engine.pageList(), "[]")
        try await sample.settle()
        model.begin(name: "Tetons · East face")
        let draft = try XCTUnwrap(model.editor)
        let relief = try XCTUnwrap(draft.source)
        XCTAssertEqual(relief.name, "Relief")
        XCTAssertFalse(relief.usesLinkedFiles)
        for _ in 0..<30 where sample.window.attachedSheet == nil { try await sample.settle() }
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        try await Task.sleep(for: .milliseconds(550))
        let image = try await StudioWindowCapture.capture(sheet)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        try png.write(to: sample.output.appending(path: "studio-scene-create.png"), options: .withoutOverwriting)

        let undo = try XCTUnwrap(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        model.commit(draft)
        undo.endUndoGrouping()
        undo.groupsByEvent = true
        let created = try XCTUnwrap(model.selected, draft.error ?? "Expected a 3D scene")
        XCTAssertEqual(created.layerId, relief.layerId)
        XCTAssertEqual(created.name, "Tetons · East face")
        XCTAssertEqual(created.crop.minX, relief.extent.minX)
        XCTAssertEqual(created.styleScaleDenominator, relief.styleScaleDenominator)
        for _ in 0..<30 where sample.window.attachedSheet != nil { try await sample.settle() }
        XCTAssertNil(sample.window.attachedSheet)
        try await sample.settle()
        try await sample.capture("scene-summary")

        let copy = sample.output.appending(path: "Tetons Scene.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: copy, ofType: "com.bettercartography.bcarto.project", for: .saveToOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let (opened, existing) = try await NSDocumentController.shared.openDocument(withContentsOf: copy, display: true)
        let map = try XCTUnwrap(opened as? MapDocument)
        defer { map.close() }
        XCTAssertFalse(existing)
        XCTAssertNotEqual(document.engine.documentId(), map.engine.documentId())
        let host = try XCTUnwrap(map.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        try await sample.settle()
        let reopened = try showScenes(host)
        let restored = try XCTUnwrap(reopened.selected)
        XCTAssertEqual(restored.sceneId, created.sceneId)
        XCTAssertEqual(restored.layerId, created.layerId)
        XCTAssertEqual(restored.name, created.name)
        XCTAssertEqual(restored.revision, created.revision)
        XCTAssertTrue(restored.sourceCurrent && !restored.usesLinkedFiles)
        XCTAssertEqual(map.engine.pageList(), "[]")
    }
}
