// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct MapDocumentSaveLifecycleTests {
    private let type = "com.bettercartography.bcarto.project"

    @Test func immediateGradientEditAndRepeatedSavesPreserveStyleIdentityAndUndo() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let document = MapDocument()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("lake.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        document.importFile(at: source)
        manager.endUndoGrouping()
        let layer = try #require(document.engine.listLayers().first)
        let gradientJSON = ##"{"rules":[{"name":"Lake","symbol":{"layers":[{"type":"fill","color":"#90caf9","gradient":{"kind":{"type":"linear","angle_deg":90},"stops":[{"offset":0,"color":"#bbdefb"},{"offset":1,"color":"#1e88e5"}]}}]}}]}"##
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Set gradient fixture") {
            try $0.setStyle(layerId: layer.id, json: gradientJSON)
        })
        manager.endUndoGrouping()
        let original = try document.engine.styleRules(layerId: layer.id)
        let documentID = document.engine.documentId()
        let package = directory.appendingPathComponent("gradient.bcarto")
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }

        var ocean = original
        let first = try #require(ocean.rules.first?.layers.first)
        guard case let .fill(_, gradient) = first else {
            Issue.record("The fixture must contain a gradient fill")
            return
        }
        _ = try #require(gradient)
        ocean.rules[0].layers[0] = .fill(color: .constant(StyleColor(r: 169, g: 211, b: 242, a: 255)), gradient: gradient)
        let edited = ocean
        let pendingStyle = PendingDocumentEdit()
        var commits = 0
        var editError: Error?
        // Match the inspector's pending 100 ms style commit. Save must take it
        // immediately, preserve the gradient, and cancel the later callback.
        pendingStyle.schedule(in: document.pendingEdits, after: .milliseconds(100)) {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            #expect(document.performEngineEdit("Change Style", onError: { editError = $0 }) {
                try $0.setStyleRules(layerId: layer.id, rules: edited)
            })
            commits += 1
        }
        #expect(document.isDocumentEdited)
        document.save(nil)
        try await requireReleasedSaveActivity(document)
        #expect(editError == nil)
        #expect(commits == 1)
        #expect(!document.pendingEdits.hasPendingEdits)
        #expect(!document.isDocumentEdited)
        try expectSavedStyle(edited, documentID: documentID, layerID: layer.id, package: package)

        // This is a bounded debounce/lifecycle regression, not a reproduction
        // or diagnosis of the historical ten-second AppKit freeze in #293.
        let revision = document.engine.revision()
        try await Task.sleep(for: .milliseconds(180))
        #expect(commits == 1)
        #expect(document.engine.revision() == revision)
        document.save(nil)
        try await requireReleasedSaveActivity(document)
        #expect(!document.isDocumentEdited)
        #expect(document.engine.documentId() == documentID)
        try expectSavedStyle(edited, documentID: documentID, layerID: layer.id, package: package)

        manager.undo()
        #expect(document.isDocumentEdited)
        document.save(nil)
        try await requireReleasedSaveActivity(document)
        #expect(!document.isDocumentEdited)
        try expectSavedStyle(original, documentID: documentID, layerID: layer.id, package: package)
        manager.redo()
        #expect(document.isDocumentEdited)
        document.save(nil)
        try await requireReleasedSaveActivity(document)
        #expect(!document.isDocumentEdited)
        try expectSavedStyle(edited, documentID: documentID, layerID: layer.id, package: package)
    }

    private func requireReleasedSaveActivity(_ document: MapDocument) async throws {
        var released = false
        document.performActivity(withSynchronousWaiting: false) { done in
            done()
            released = true
        }
        // A loaded runner has taken 3.4 s for one save. Giving up early closes the
        // document in mid-save, and AppKit then withholds every later menu action
        // in this process, failing unrelated suites.
        let deadline = ContinuousClock.now + .seconds(40)
        while !released && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(released, "Save must release its AppKit document activity")
    }

    private func expectSavedStyle(_ expected: StyleRules, documentID: String, layerID: String, package: URL) throws {
        let reopened = Engine()
        try reopened.openPackage(path: package.path)
        #expect(reopened.documentId() == documentID)
        #expect(try reopened.styleRules(layerId: layerID) == expected)
    }
}
