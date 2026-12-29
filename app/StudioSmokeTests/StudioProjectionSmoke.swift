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
        let table = try XCTUnwrap(sample.controller.canvas?.table)
        sample.controller.toggleAttributeTable(nil)
        func waitForTable() async throws {
            let end = ContinuousClock.now.advanced(by: .seconds(45))
            repeat {
                try await sample.settle()
                guard ContinuousClock.now < end else { throw StudioSample.Failure.terrainDidNotSettle }
            } while table.loading || table.total != 24
        }
        try await waitForTable()
        XCTAssertTrue(table.rows.contains { $0.id == 8 })
        table.selection = [8]
        try await sample.settle()
        func measureRiver() async throws -> MeasurementInspectorModel {
            XCTAssertEqual(table.hostSelection, [8])
            XCTAssertEqual(doc.state.selectedFeatureLayerID, sample.rivers)
            XCTAssertEqual(doc.state.selectedFeatureIDs, [8])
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
        try await capture(MeasurementInspector(model: original), "river-measure")
        XCTAssertEqual(original.extentOrigin, .example)
        let relief = try XCTUnwrap(doc.state.layers.first { $0.kind == "terrain" })
        let blocked = ProjectionPickerModel(engine: doc.engine, currentCrs: firstCRS, viewExtent: doc.state.extent,
            tab: .custom, state: doc.state) { _ in XCTFail("Applied a blocked preview") }
        blocked.customTextBinding.wrappedValue = "EPSG:3857"
        try await settle(blocked)
        XCTAssertTrue(blocked.needsHiddenTerrain)
        XCTAssertFalse(blocked.canApply)
        try await capture(ProjectionPicker(model: blocked), "projection-terrain")
        let history = try XCTUnwrap(doc.undoManager)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        history.beginUndoGrouping()
        XCTAssertTrue(doc.performEngineEdit("Hide Relief") { engine in
            try engine.setLayerVisibility(id: relief.id, visible: false)
            return true
        })
        history.endUndoGrouping()
        try await waitForTable()
        XCTAssertEqual(table.hostSelection, [8])
        let initial = try doc.engine.projectJson()
        let picker = ProjectionPickerModel(engine: doc.engine, currentCrs: firstCRS, viewExtent: doc.state.extent,
            tab: .custom, state: doc.state) { crs in
            XCTAssertTrue(doc.applyProjection(crs))
        }
        func settle(_ picker: ProjectionPickerModel) async throws {
            let end = ContinuousClock.now.advanced(by: .seconds(90))
            while case .loading = picker.preview {
                guard ContinuousClock.now < end else { throw StudioSample.Failure.terrainDidNotSettle }
                try await sample.settle()
            }
        }
        picker.customTextBinding.wrappedValue = "EPSG:999999"
        XCTAssertFalse(picker.canApply)
        try await settle(picker)
        guard case .failed = picker.preview else { return XCTFail("Unknown code displayed a preview") }
        picker.apply()
        XCTAssertEqual(try doc.engine.projectJson(), initial)
        try await capture(ProjectionPicker(model: picker), "projection-error")
        picker.customTextBinding.wrappedValue = "EPSG:3857"
        try await settle(picker)
        XCTAssertTrue(picker.canApply, picker.applyExplanation ?? "")
        try await capture(ProjectionPicker(model: picker), "projection")
        history.beginUndoGrouping()
        picker.apply()
        history.endUndoGrouping()
        XCTAssertEqual(doc.engine.crs(), "EPSG:3857")
        try await waitForTable()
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
        try await waitForTable()
        XCTAssertEqual(table.hostSelection, [8])
    }
}
