// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension LocalCoverSmoke {
    /// The source panel's shared snapshot omits Swiss-specific tile checksums.
    private struct SwissReceipt: Decodable {
        struct Snapshot: Decodable {
            struct Asset: Decodable { let publishedChecksum: String }
            let survey: CatalogSwissSurvey
            let resolvedAssets: [Asset]
        }
        let snapshot: Snapshot
    }

    @MainActor
    func reviewSwissSurvey(journey: Journey) async throws {
        let failures = testRun?.failureCount
        try journey.log("Reviewing synthetic swissALTI3D terrain on the Matterhorn seam")
        let text = try String(contentsOf: journey.root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(text.trimmingCharacters(in: .whitespacesAndNewlines)))
        let manager = NSDocumentController.shared
        let document = MapDocument()
        document.fileType = "com.bettercartography.bcarto.project"
        document.markDocumentNonUndoableChange()
        manager.addDocument(document)
        defer { if manager.documents.contains(document) { document.close() } }
        document.makeWindowControllers()
        document.showWindows()
        let engine = document.engine
        try engine.installSwissSmoke(port: port)
        engine.setJobJournalDirectory(path: journey.root.appending(path: "swiss-jobs").path)
        document.catalogJobs.attach()
        _ = try engine.setCrs(crs: "EPSG:2056")
        document.changed()
        let item = try CatalogRegionSource.lookup("Höhenmodell", in: engine)
        guard item.datasetId == CatalogSwissSurvey.dataset else { return XCTFail("Expected swissALTI3D") }
        XCTAssertEqual(item.language, "de")
        XCTAssertEqual(item.credit, "Federal Office of Topography swisstopo")
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1440, height: 980))
        window.makeKeyAndOrderFront(nil)
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        model.reviewSavedSource(item.datasetId)
        await model.settle()
        let revision = engine.revision()
        let choice = CatalogSwissChoice(year: 2024, spacing: "2")
        model.layerName = "Synthetic Swiss terrain"
        model.chooseArea(CatalogSwissSurvey.matterhorn)
        model.chooseSurvey(choice)
        await model.settle()
        let cached = try XCTUnwrap(model.plan?.serviceOptions?.survey, model.planError ?? "Missing cached review")
        XCTAssertFalse(cached.searched)
        model.findSwissSurveys()
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Find Surveys failed")
        let survey = try XCTUnwrap(plan.serviceOptions?.survey)
        guard survey.searched, survey.choice == choice, survey.gaps.isEmpty,
              survey.tiles.map(\.cell.key) == ["2616-1091", "2617-1091"],
              survey.tiles.map(\.year) == [2024, 2024],
              survey.tiles.map(\.checksum) != cached.tiles.map(\.checksum) else {
            return XCTFail("Expected the two synthetic 2024 survey tiles at 2 m")
        }
        XCTAssertEqual(plan.destination.destinationHost, item.host)
        XCTAssertEqual(plan.credential, .none)
        XCTAssertEqual(plan.licence.attribution, item.credit)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertTrue(engine.listLayers().isEmpty)
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "Survey Add unavailable")
        let job = try XCTUnwrap(model.add(), model.addError ?? "Survey Add did not start")
        try await journey.wait("Swiss Add") { document.catalogJobs.last?.id == job }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: plan.planId))
        let delivery = try XCTUnwrap(status.verifiedDelivery(plan: plan.planId, job: job, role: item.datasetId,
            revision: engine.revision(), acceptedJobs: [], reviewedTransfer: plan.transfer))
        let layer = delivery.layerId
        let source = try XCTUnwrap(engine.layerSource(layerId: layer))
        let saved = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: source)
        XCTAssertEqual(saved.snapshot.planId, plan.planId)
        XCTAssertEqual(saved.snapshot.completeness, .complete)
        XCTAssertEqual(saved.snapshot.resolvedAssets.count, 2)
        try await journey.wait("Synthetic elevation in layer list") { document.state.layers.contains { $0.id == layer } }
        try journey.capture(window, "catalog-swissalti3d-delivery")
        let package = journey.root.appending(path: "\(item.datasetId).bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.close()
        try await journey.wait("Close Swiss map") { !manager.documents.contains(document) }
        let cold = Engine()
        try cold.openPackage(path: package.path)
        XCTAssertEqual(cold.listLayers().map(\.id), [layer])
        let offline = try CatalogJSON.decode(CatalogOfflineReport.self, from: cold.catalogOfflineReadiness(layerId: layer))
        XCTAssertTrue(offline.ready)
        XCTAssertEqual(offline.layers.map(\.kind), ["terrain"])
        let json = try XCTUnwrap(cold.layerSource(layerId: layer))
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
        XCTAssertEqual(report.snapshot, saved.snapshot)
        XCTAssertEqual(report.snapshot.datasetId, item.datasetId)
        XCTAssertEqual(report.layerName, "Synthetic Swiss terrain")
        XCTAssertEqual(report.attributionText, item.credit)
        XCTAssertEqual(report.rights?.printing, .conditional)
        let receipt = try CatalogJSON.decode(SwissReceipt.self, from: json).snapshot
        XCTAssertEqual(receipt.survey, survey)
        XCTAssertEqual(receipt.resolvedAssets.map(\.publishedChecksum), survey.tiles.map(\.checksum))
        try await exportSwissTerrain(cold, item: item, to: journey.root.appending(path: "\(item.datasetId).svg"))
        if failures == testRun?.failureCount {
            try journey.log("Reopened synthetic swissALTI3D offline, refused uncredited printing and verified the credited terrain SVG.")
        }
    }

    @MainActor
    private func exportSwissTerrain(_ engine: Engine, item: CatalogRegionSource, to url: URL) async throws {
        _ = try engine.pageAdd(specJson: #"{"size_pt":[960,1008]}"#)
        let page = try XCTUnwrap(engine.resolvePageRange(pages: "1").first)
        // Centre the frame on the same LV95 seam as the session's terrain sample check.
        _ = try engine.artAddFrame(pageId: page,
            specJson: #"{"at_pt":[40,40],"size_pt":[96,96],"center":[2617000,1091695],"scale_denominator":1000}"#)
        try await checkRegionalSVG(engine, page: page, id: item.datasetId, credit: item.credit, url: url)
    }
}
