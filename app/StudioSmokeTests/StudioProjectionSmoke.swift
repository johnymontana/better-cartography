// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioProjectionAndMeasurement() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        try await sample.resize(1290, 824)
        let presenter = try XCTUnwrap(sample.window.contentViewController)
        func capture<V: View>(_ root: V, _ state: String) async throws {
            let host = NSHostingController(rootView: root)
            host.sizingOptions = .preferredContentSize
            presenter.presentAsSheet(host)
            try await sample.settle()
            let sheet = try XCTUnwrap(sample.window.attachedSheet)
            let image = try await StudioWindowCapture.capture(sheet)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-\(state).png"), options: .withoutOverwriting)
            presenter.dismiss(host)
            try await sample.settle()
        }
        func measureRiver() async throws -> MeasurementInspectorModel {
            doc.state.selectedLayerIDs = [sample.rivers]
            doc.state.selectedFeatureLayerID = sample.rivers
            doc.state.selectedFeatureIDs = [8]
            let model = MeasurementInspectorModel(document: doc)
            XCTAssertEqual(model.input, "feature")
            await model.measure()?.value
            XCTAssertNotNil(model.measured, model.message ?? "")
            return model
        }
        let original = try await measureRiver()
        let before = try XCTUnwrap(original.measured)
        let firstCRS = doc.engine.crs()
        XCTAssertGreaterThan(before.lengthM, 0)
        XCTAssertEqual(before.areaM2, 0)
        let initial = try doc.engine.projectJson()
        try await capture(MeasurementInspector(model: original), "river-measure")
        let picker = ProjectionPickerModel(engine: doc.engine, currentCrs: firstCRS, viewExtent: doc.state.extent,
            tab: .custom, state: doc.state) { crs in
            XCTAssertTrue(doc.performEngineEdit("Change Projection") { try $0.setCrs(crs: crs) })
        }
        func settle() async throws {
            let end = ContinuousClock.now.advanced(by: .seconds(90))
            while case .loading = picker.preview {
                guard ContinuousClock.now < end else { throw StudioSample.Failure.terrainDidNotSettle }
                try await sample.settle()
            }
        }
        picker.customTextBinding.wrappedValue = "EPSG:999999"
        XCTAssertFalse(picker.canApply)
        try await settle()
        guard case .failed = picker.preview else { return XCTFail("Unknown code displayed a preview") }
        picker.apply()
        XCTAssertEqual(try doc.engine.projectJson(), initial)
        try await capture(ProjectionPicker(model: picker), "projection-error")
        picker.customTextBinding.wrappedValue = "EPSG:3857"
        try await settle()
        XCTAssertTrue(picker.canApply, picker.applyExplanation ?? "")
        try await capture(ProjectionPicker(model: picker), "projection")
        let history = try XCTUnwrap(doc.undoManager)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        history.beginUndoGrouping()
        picker.apply()
        history.endUndoGrouping()
        XCTAssertEqual(doc.engine.crs(), "EPSG:3857")
        let changed = try await measureRiver()
        let after = try XCTUnwrap(changed.measured)
        XCTAssertEqual(before.lengthM, after.lengthM, accuracy: 0.000001)
        XCTAssertEqual(before.sourceCrs, after.sourceCrs)
        XCTAssertEqual(before.policy, after.policy)
        try await capture(MeasurementInspector(model: changed), "river-reprojected")
        let custom = MeasurementInspectorModel(document: doc)
        custom.input = "wkt"
        custom.wkt = "LINESTRING(-111 46,-110.9 46.1)"
        custom.sourceCrs = "+proj=longlat +ellps=clrk66 +nadgrids=carto-missing-test-grid.tif +type=crs"
        await custom.measure()?.value
        XCTAssertNil(custom.measured)
        XCTAssertNotNil(custom.message)
        try await capture(MeasurementInspector(model: custom), "missing-grid")
        XCTAssertEqual(history.undoActionName, "Change Projection")
        history.undo()
        XCTAssertEqual(doc.engine.crs(), firstCRS)
    }
}
