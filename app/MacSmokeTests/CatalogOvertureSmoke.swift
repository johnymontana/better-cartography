// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The shared synthetic district crosses two pinned GeoParquet parts.
final class CatalogOvertureSmoke: XCTestCase {
    @MainActor
    func testDistrictProjectionAndLocalVerification() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let portText = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(portText.trimmingCharacters(in: .whitespacesAndNewlines)))
        let bytes = try Data(contentsOf: root.appending(path: "overture-district.json"))
        let fixture = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        let source = root.appending(path: "District.geojson")
        let polygon = try XCTUnwrap(fixture["district"])
        try JSONSerialization.data(withJSONObject: polygon).write(to: source)
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 990))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)

        func capture(_ name: String) async throws {
            try await Task.sleep(for: .milliseconds(500))
            let view = try XCTUnwrap(window.contentView)
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: rep)
            let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
        }
        func wait(_ reason: String, until ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail(reason)
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(100))
            }
        }

        document.importFile(at: source)
        let layer = try XCTUnwrap(document.state.layers.first?.id)
        let package = root.appending(path: "District.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.engine.setJobJournalDirectory(path: root.appending(path: "district-jobs").path)
        try document.engine.setCatalogOvertureFixturePort(port: port)
        document.catalogJobs.attach()
        let revision = document.engine.revision()
        let request = try XCTUnwrap(fixture["request"] as? [String: Any])
        let json = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
        let reference = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: document.engine.catalogPlan(requestJson: json))
        XCTAssertEqual(reference.serviceOptions?.overture?.fields, ["id", "height", "geometry"])
        let invalid = try XCTUnwrap(fixture["invalid_field"] as? String)
        XCTAssertThrowsError(try document.engine.catalogPlan(
            requestJson: json.replacingOccurrences(of: "height", with: invalid)))

        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        XCTAssertTrue(controller.showCatalog(query: "buildings"))
        await catalog.settleInterpretation()
        document.state.selectedFeatureLayerID = layer
        document.state.selectedFeatureIDs = [0]
        catalog.chooseSelectedPolygon()
        catalog.areaRule = .clip
        catalog.select("overture.buildings")
        await catalog.settle()
        let full = try XCTUnwrap(catalog.plan)
        catalog.setOverture(.init(fields: ["height"], split: true))
        XCTAssertFalse(catalog.canAdd)
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan, catalog.planError ?? "Missing district plan")
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "No plan")
        XCTAssertNotEqual(full.planId, plan.planId)
        XCTAssertEqual(plan.area.kind.name, "selected_polygon")
        XCTAssertEqual(plan.serviceOptions?.overture, reference.serviceOptions?.overture)
        XCTAssertNil(plan.estimates.downloadBytes.value)
        XCTAssertNotNil(plan.transfer?.checkpointBudget)
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertNil(document.catalogJobs.live)
        try await capture("overture-district")

        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        try await wait("Add did not finish") { document.catalogJobs.last?.id == job }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        let status = try CatalogJSON.decode(CatalogTransferStatus.self,
            from: document.engine.catalogTransferStatus(planId: plan.planId))
        let delivery = try XCTUnwrap(status.delivery)
        XCTAssertEqual(delivery.jobId, job)
        XCTAssertEqual(status.attempt?.usage.observedBodyBytes, 17_419)
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self,
            from: XCTUnwrap(document.engine.layerSource(layerId: delivery.layerId)))
        XCTAssertEqual(report.snapshot.deliveredCount, 3)
        XCTAssertEqual(report.snapshot.release.id, plan.release.id)
        XCTAssertNotNil(report.attributionText)
        let subset = try XCTUnwrap(report.snapshot.overture)
        XCTAssertEqual(subset.options, plan.serviceOptions?.overture)
        XCTAssertEqual(subset.localSha256.count, 64)
        let offline = LayerOfflineModel(document: document, layerID: delivery.layerId)
        offline.attach()
        defer { offline.detach() }
        offline.prepare()
        XCTAssertNil(offline.refusal)
        try await wait("Local verification did not finish") { offline.last != nil }
        let result = try XCTUnwrap(offline.last?.resultJson, offline.last?.diagnostic ?? "Missing result")
        let outcome = try CatalogJSON.decode(CatalogOfflineOutcome.self, from: result)
        XCTAssertEqual(outcome.verifiedSubsetSha256, subset.localSha256)
        XCTAssertTrue(outcome.pinned.isEmpty)
        controller.showMap()
        try await capture("overture-subset")
    }
}
