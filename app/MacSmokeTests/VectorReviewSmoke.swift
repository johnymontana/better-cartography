// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    func vectorDocument(_ tag: String, _ inputs: [(name: String, features: String)]) throws -> MapDocument {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        for input in inputs {
            let file = root.appending(path: "\(tag)-\(input.name).geojson")
            let json = #"{"type":"FeatureCollection","features":[\#(input.features)]}"#
            try Data(json.utf8).write(to: file, options: .withoutOverwriting)
            _ = try document.engine.importVector(path: file.path, name: input.name)
        }
        document.consumeNativeHistory()
        document.state.refresh(from: document.engine)
        document.makeWindowControllers()
        let window = try XCTUnwrap(document.windowControllers.first?.window)
        window.setContentSize(NSSize(width: 1320, height: 1000))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        return document
    }

    func vectorReads(_ source: String) -> [FakeTurn] {
        [analysisTurn("host_selection_get"), analysisTurn("layer_tree_list"),
         analysisTurn("data_layer_describe", #"{"layer_id":"\#(source)"}"#)]
    }

    func vectorPreview(_ request: String) -> [FakeTurn] {
        ["data.derived.describe", "data.derived.preview"].flatMap { name in
            [analysisTurn("switch_phase", #"{"phase":"document_data","reason":"\#(name)"}"#),
             analysisTurn(name.replacingOccurrences(of: ".", with: "_"), #"{"request":\#(request)}"#)]
        }
    }

    func nativePreview(_ document: MapDocument, name: String) async throws -> DerivedVectorRecipeModel {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let form = try XCTUnwrap(controller.processingWorkspace?.derived)
        try await wait("Native recipe sources") { !form.listing.isLoading }
        let revision = document.engine.revision()
        let estimate = try XCTUnwrap(form.estimate(), form.listingError ?? "Missing estimate")
        await estimate.value
        let preview = try XCTUnwrap(form.run(), form.notice ?? "Missing preview")
        await preview.value
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertTrue(form.canApply, form.notice ?? "Unusable preview")
        try await Task.sleep(for: .milliseconds(350))
        try capture(XCTUnwrap(controller.window), name)
        return form
    }

    func checkFeatures() async throws {
        let parcels = #"""
        {"type":"Feature","properties":{"code":"a"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
        {"type":"Feature","properties":{"code":"b"},"geometry":{"type":"Polygon","coordinates":[[[0.98,0],[2,0],[2,1],[0.98,1],[0.98,0]]]}}
        """#
        let bow = #"{"type":"Feature","properties":{"code":"bow","label":"Crossed"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[2,0],[0,2],[0,0]]]}}"#
        let document = try vectorDocument("geometry", [("Parcels", parcels), ("Defects", bow)])
        defer { document.close() }
        let engine = document.engine
        let source = try XCTUnwrap(engine.listLayers().first { $0.name == "Parcels" }).id
        document.state.selectedLayerIDs = [source]
        func check(_ id: String) -> FakeTurn {
            analysisTurn("data_geometry_check", #"{"request":{"source":"\#(id)","key_column":"code","coverage_tolerance":0}}"#)
        }
        let inspection = try await inspectSpatial(document, goal: "Why do these parcels overlap?", skill: "geometry-check",
            calls: vectorReads(source) + [check(source)], captureName: "geometry-coverage")
        XCTAssertTrue(inspection.detail.contains("overlap"))
        let defects = try XCTUnwrap(engine.listLayers().first { $0.name == "Defects" }).id
        document.state.selectedLayerIDs = [defects]
        let spec = #"{"source":"\#(defects)","key_column":"code","name":"Repaired","keys":["bow"],"repair":true}"#
        _ = try await inspectSpatial(document, goal: "Repair invalid geometry for key bow in a separate copy",
            skill: "geometry-check", calls: vectorReads(defects) + [check(defects)] + vectorPreview(spec),
            captureName: "geometry-repair", open: true)
        let form = try await nativePreview(document, name: "geometry-preview")
        XCTAssertEqual(form.preview?.repair?.changes.first?.after?.pieces, 2)
        XCTAssertEqual(form.preview?.request.keys, ["bow"])
        let before = engine.revision()
        XCTAssertTrue(form.apply())
        XCTAssertEqual(engine.listLayers().count, 3)
        document.undoManager?.undo()
        try await wait("Undo repaired copy") { engine.revision() == before + 2 }
        XCTAssertEqual(Set(engine.listLayers().map(\.id)), [source, defects])
    }
}
