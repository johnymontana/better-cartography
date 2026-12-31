// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// Host the actual workspace in a new document. Only the test-owned window
/// is captured. Buttons are driven via their models, without OS automation.
final class ExtractSmoke: XCTestCase {
    @MainActor
    func testExtractVector() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected the isolated smoke app") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let evidence = root.appendingPathComponent("evidence", isDirectory: true)
        do {
            try await exercise(root, evidence: evidence)
            try append("Verified two extracted features, cancellation, replacement and native Undo.", to: evidence)
        } catch {
            try? append("Failed: \(error)", to: evidence)
            throw error
        }
    }

    @MainActor private func append(_ line: String, to evidence: URL) throws {
        print("Extract Vector: \(line)")
        let output = try FileHandle(forWritingTo: evidence.appendingPathComponent("smoke.log"))
        defer { try? output.close() }
        try output.seekToEnd()
        try output.write(contentsOf: Data("\(Date()) Extract Vector: \(line)\n".utf8))
    }

    @MainActor private func exercise(_ root: URL, evidence: URL) async throws {
        let file = root.appendingPathComponent("trailheads.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"code":"B","name":"South"},"geometry":{"type":"Point","coordinates":[1,1]}},
         {"type":"Feature","properties":{"code":"C","name":"West"},"geometry":{"type":"Point","coordinates":[0,2]}},
         {"type":"Feature","properties":{"code":"A","name":"North"},"geometry":{"type":"Point","coordinates":[1,3]}}
        ]}
        """#.utf8).write(to: file, options: .withoutOverwriting)
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let undo = try XCTUnwrap(document.undoManager)
        undo.groupsByEvent = false
        func edit(_ action: () -> Bool) -> Bool {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return action()
        }
        let imported = edit {
            document.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) {
                _ = try $0.importVector(path: file.path, name: "Trailheads")
                return true
            }
        }
        guard imported else { return XCTFail("Failed to import fixture") }
        let source = try XCTUnwrap(document.state.layers.first?.id)
        document.state.selectedLayerIDs = [source]
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let workspace = try XCTUnwrap(controller.processingWorkspace)
        let model = workspace.derived
        let window = try XCTUnwrap(controller.window)
        NSApp.activate()
        window.setContentSize(NSSize(width: 1300, height: 790))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)

        func open(_ layer: String) async throws {
            controller.showProcessing(.extract, sourceID: layer)
            XCTAssertNil(window.attachedSheet, "Opening the extract should not require discarding a draft")
            XCTAssertTrue(controller.isProcessingVisible && workspace.recipe == .extract)
            XCTAssertTrue(controller.inspector?.workspaceOverride === workspace.results)
            let deadline = ContinuousClock.now.advanced(by: .seconds(30))
            while model.listing.isLoading && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(100))
            }
            XCTAssertFalse(model.listing.isLoading)
            XCTAssertNil(model.listingError)
        }

        func closeCompletedRecipe() throws {
            // Add to Map and Replace finish the task. Show Map alone parks
            // the draft and would prompt before opening the saved result.
            let close = try XCTUnwrap(workspace.onClose)
            close()
            XCTAssertFalse(controller.isProcessingVisible)
            XCTAssertFalse(workspace.mounted)
            XCTAssertEqual(controller.studio.mode, .drawing)
        }

        func preview(_ name: String) async throws -> DerivedVectorReport {
            let estimate = try XCTUnwrap(model.estimate(), model.listingError ?? "No estimate")
            await estimate.value
            let plan = try XCTUnwrap(model.plan, model.notice ?? model.listingError ?? "Estimation failed")
            XCTAssertEqual(plan.sourceRows, 3)
            let run = try XCTUnwrap(model.run(), model.notice ?? "Run did not start")
            if name == "extract" {
                XCTAssertTrue(controller.switchStudio(to: .drawing))
                XCTAssertFalse(controller.isProcessingVisible)
                await run.value
                controller.toggleProcessing(nil)
                XCTAssertTrue(controller.isProcessingVisible)
                XCTAssertEqual(model.keys, "A\nB")
                XCTAssertNotNil(model.preview, "Leaving the task must not stop the job")
                controller.toggleProcessing(nil)
                XCTAssertEqual(controller.studio.mode, .drawing)
                controller.toggleProcessing(nil)
                XCTAssertTrue(model.canApply, "Returning to the recipe must preserve its review")
            } else {
                await run.value
            }
            let report = try XCTUnwrap(model.preview, model.notice ?? "Missing preview")
            XCTAssertEqual(report.rows, 2)
            XCTAssertTrue(model.canApply, report.conflicts.joined(separator: ", "))
            try await Task.sleep(for: .milliseconds(550))
            XCTAssertTrue(window.isVisible)
            let view = try XCTUnwrap(window.contentView)
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: bitmap)
            let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
            try png.write(to: evidence.appendingPathComponent("\(name).png"), options: .withoutOverwriting)
            try append("\(name) staged \(report.rows) of \(report.sourceRows) features.", to: evidence)
            return report
        }

        let initial = document.engine.revision()
        try await open(source)
        model.keyColumn = "code"
        model.useKeys = true
        model.name = "Northern and southern trailheads"
        XCTAssertFalse(model.canEstimate, "An empty key list must never select every feature")
        model.keys = "A\nB"
        let estimate = try XCTUnwrap(model.estimate())
        await estimate.value
        let planned = try XCTUnwrap(model.plan, model.notice ?? model.listingError ?? "First estimate disappeared")
        XCTAssertEqual(planned.sourceRows, 3)
        let cancelled = try XCTUnwrap(model.run(), model.notice ?? model.listingError ?? "Run did not start")
        model.discard()
        await cancelled.value
        XCTAssertFalse(model.apply())
        XCTAssertNil(model.preview)
        let first = try await preview("extract")
        XCTAssertEqual(initial, document.engine.revision())
        guard edit({ model.apply() }) else { return XCTFail(model.notice ?? "No extract added") }
        try closeCompletedRecipe()
        let id = try XCTUnwrap(document.state.selectedLayerID)
        func savedSource() throws -> DerivedVectorStatus {
            let rows = try CatalogJSON.decode([DerivedVectorStatus].self, from: document.engine.derivedResults())
            return try XCTUnwrap(rows.first { $0.layer == id })
        }
        let original = try savedSource()
        XCTAssertFalse(original.stale)
        XCTAssertFalse(original.snapshot.isEmpty)
        XCTAssertNotEqual(id, source)
        XCTAssertEqual(document.engine.listLayers().count, 2)
        XCTAssertEqual(undo.undoActionName, "Extract Vector")
        undo.undo()
        XCTAssertEqual(document.engine.listLayers().map(\.id), [source])
        undo.redo()
        XCTAssertEqual(try document.engine.describeLayer(layerId: id).rowCount, 2)
        let changed = edit {
            document.performEngineEdit("Rename trailheads", onError: { XCTFail(String(describing: $0)) }) {
                try $0.setColumn(layerId: source, name: "name", expr: "'Updated'")
                return true
            }
        }
        guard changed else { return XCTFail("Cannot update source") }
        try await open(id)
        let old = try XCTUnwrap(model.selected)
        XCTAssertEqual(old.request.source, source)
        XCTAssertEqual(old.request.replace, id)
        XCTAssertTrue(old.stale)
        XCTAssertEqual(old.snapshot, original.snapshot)
        let rerun = try await preview("extract-rerun")
        XCTAssertEqual(rerun.changed, 2)
        XCTAssertNotEqual(rerun.snapshot, first.snapshot)
        guard edit({ model.apply() }) else { return XCTFail(model.notice ?? "Cannot replace") }
        try closeCompletedRecipe()
        XCTAssertEqual(document.state.selectedLayerID, id)
        XCTAssertEqual(undo.undoActionName, "Replace Extract")
        let updated = try savedSource()
        XCTAssertFalse(updated.stale)
        XCTAssertNotEqual(updated.snapshot, original.snapshot)
        undo.undo()
        try await open(id)
        let restored = try XCTUnwrap(model.selected)
        XCTAssertEqual(restored.snapshot, old.snapshot)
        XCTAssertTrue(restored.stale)
        controller.showMap()
    }
}
