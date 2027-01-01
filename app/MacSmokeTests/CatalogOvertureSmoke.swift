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

        func capture(_ name: String, sheet: NSWindow? = nil) async throws {
            try await Task.sleep(for: .milliseconds(500))
            let view = try XCTUnwrap((sheet ?? window).contentView)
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

        // The same loopback district includes roads and places. Only
        // those two reviewed roles can run. Omit the remote elevation
        // provider and verify the exact published child in Prepare Offline.
        controller.showCatalog()
        catalog.browse(.suggested)
        let area = CatalogAreaKind.typedBounds(bounds: .init(west: 13.39, south: 52.51, east: 13.4, north: 52.52))
        catalog.chooseArea(area)
        await catalog.settle()
        let recipes = try XCTUnwrap(controller.catalogWorkspace?.recipes)
        recipes.refresh(area: area)
        await recipes.settle()
        recipes.select("hiking")
        recipes.customizing = true
        recipes.choose(.init(kind: "omit"), for: "relief")
        recipes.choose(.init(kind: "omit"), for: "water")
        await recipes.settle()
        try await wait("Customize sources did not open") { window.attachedSheet?.isVisible == true }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let reviewed = try XCTUnwrap(recipes.plan)
        XCTAssertEqual(reviewed.recipeId, "hiking")
        let work = reviewed.roles.compactMap(\.plan)
        guard work.map(\.datasetId) == ["overture.transportation", "overture.places"],
              !reviewed.needsSeparateApproval,
              work.allSatisfy({ $0.destination.destinationHost == "127.0.0.1:\(port)" }) else {
            return XCTFail("Hiking must use only the isolated district server")
        }
        recipes.review()
        XCTAssertEqual(recipes.reviewedID, reviewed.recipePlanId)
        try await capture("catalog-hiking-review", sheet: sheet)
        let groupJob = try XCTUnwrap(recipes.add(), recipes.addError ?? "Group did not start")
        recipes.customizing = false
        try await wait("Group did not finish") { document.catalogJobs.last?.id == groupJob }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        try await wait("Group is missing from the document") { recipes.delivered != nil }
        let group = try XCTUnwrap(recipes.delivered)
        XCTAssertFalse(group.partial)
        XCTAssertEqual(group.recipePlanId, reviewed.recipePlanId)
        XCTAssertEqual(group.roles.map(\.status), ["omitted", "omitted", "added", "added"])
        let pathRole = try XCTUnwrap(group.roles.first { $0.role == "paths" })
        let child = try XCTUnwrap(pathRole.layerId)
        let expectedHash = try XCTUnwrap(pathRole.snapshot?.overture?.localSha256)
        let sourceReport = try CatalogJSON.decode(CatalogLayerSourceReport.self,
            from: XCTUnwrap(document.engine.layerSource(layerId: child)))
        XCTAssertEqual(sourceReport.snapshot.planId, work[0].planId)
        XCTAssertNotNil(sourceReport.attributionText)
        var unrelated = group
        unrelated.roles[2].snapshot?.planId = "different"
        XCTAssertFalse(unrelated.matchesReview(reviewed))
        let paths = LayerOfflineModel(document: document, layerID: child)
        paths.attach()
        defer { paths.detach() }
        paths.prepare()
        try await wait("Paths verification did not finish") { paths.last != nil || paths.refusal != nil }
        let receipt = try XCTUnwrap(paths.last?.resultJson, paths.refusal ?? "Missing paths receipt")
        let verified = try CatalogJSON.decode(CatalogOfflineOutcome.self, from: receipt)
        XCTAssertEqual(verified.layerId, child)
        XCTAssertEqual(verified.verifiedSubsetSha256, expectedHash)
        controller.showMap()
        document.state.selectedLayerIDs = [child]
        try await capture("catalog-hiking-offline")
    }
}
