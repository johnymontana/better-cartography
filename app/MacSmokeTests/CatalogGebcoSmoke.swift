// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import XCTest
@testable import BetterCartography

/// The shipped coastal extract uses the same native grid writer, M2 import,
/// job registry and document store as an Add from the reviewed CEDA ranges.
final class CatalogGebcoSmoke: XCTestCase {
    @MainActor
    func testSolentAddAndReopenWithSourceTypes() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let package = root.appending(path: "Solent.bcarto", directoryHint: .isDirectory)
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
        window.setContentSize(NSSize(width: 1440, height: 960))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        document.engine.setJobJournalDirectory(path: root.appending(path: "solent-jobs").path)
        document.catalogJobs.attach()
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        XCTAssertTrue(controller.showCatalog(query: "GEBCO"))
        await catalog.settleInterpretation()
        catalog.browse(.elevation)
        await catalog.settle()
        var choice = try XCTUnwrap(CatalogGebco(id: "gebco.2026-surface"))
        XCTAssertTrue(catalog.visibleHits.contains { $0.datasetId == choice.id })
        catalog.select(choice.id)
        catalog.chooseArea(CatalogGebco.solent)
        await catalog.settle()
        XCTAssertTrue(catalog.canAdd, catalog.addDisabledReason ?? "Missing plan")
        choice.includeTypes = true
        catalog.select(choice.id)
        await catalog.settle()
        let plan = try XCTUnwrap(catalog.plan)
        XCTAssertEqual(plan.datasetId, "gebco.2026-surface-tid")
        XCTAssertEqual(plan.release.id, "GEBCO_2026")
        XCTAssertEqual(plan.estimates.requests.value, 0)
        XCTAssertFalse(plan.destination.canRevealArea)
        XCTAssertTrue(plan.usesBundledSolent)
        XCTAssertEqual(CatalogPlanForm.networkRows(plan).first?.value, "On this Mac · Solent sample")
        try await capture(window, root: root, name: "catalog-gebco-plan")
        let job = try XCTUnwrap(catalog.add(), catalog.addError ?? "Add did not start")
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        while document.catalogJobs.last?.id != job {
            guard ContinuousClock.now < deadline else { return XCTFail("Solent Add did not finish") }
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertEqual(document.catalogJobs.last?.state, .completed, document.catalogJobs.last?.diagnostic ?? "")
        let completed = try XCTUnwrap(document.catalogJobs.cardRecord(for: plan.datasetId))
        XCTAssertNil(document.catalogJobs.cardRecord(for: "gebco.2026-sub-ice-tid"))
        let display = try XCTUnwrap(document.catalogJobs.presentation(for: completed, stages: plan.stages.map(\.rawValue)))
        XCTAssertEqual(display.sourceLabel, "Offline")
        let transfer = await document.catalogJobs.completedTransfer(completed)
        XCTAssertEqual(transfer?.attempt?.usage.requests, 0)
        XCTAssertEqual(transfer?.attempt?.usage.observedBodyBytes, 0)
        let layers = document.engine.listLayers()
        XCTAssertEqual(layers.count, 1)
        let id = try XCTUnwrap(layers.first?.id)
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: XCTUnwrap(document.engine.layerSource(layerId: id)))
        XCTAssertEqual(report.snapshot.planId, plan.planId)
        XCTAssertEqual(report.snapshot.release.id, plan.release.id)
        XCTAssertEqual(report.snapshot.resolvedAssets.count, 2)
        XCTAssertTrue(report.attributionText?.contains("10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa") == true)
        let evidence = try GebcoEvidence.read(document.engine, layer: id)
        XCTAssertTrue(evidence.matched)
        XCTAssertEqual(report.rights?.redistribution, .conditional)
        XCTAssertTrue(evidence.canExportNumericGrid(redistribution: report.rights?.redistribution))
        XCTAssertEqual(evidence.cells, 1152)
        XCTAssertEqual(evidence.sourceTypes.compactMap(\.code), [0, 16, 17, 40])
        XCTAssertEqual(evidence.sourceTypes.map(\.cells), [512, 127, 500, 13])
        let first = root.appending(path: "coast.tif")
        try document.engine.catalogExportGebco(layerId: id, path: first.path)
        try await capture(window, root: root, name: "catalog-gebco")

        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: package, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        document.close()
        let closeDeadline = ContinuousClock.now.advanced(by: .seconds(15))
        while manager.documents.contains(document) {
            guard ContinuousClock.now < closeDeadline else { return XCTFail("Solent document stayed open") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let (opened, alreadyOpen) = try await manager.openDocument(withContentsOf: package, display: true)
        let restored = try XCTUnwrap(opened as? MapDocument)
        defer { if manager.documents.contains(restored) { restored.close() } }
        XCTAssertFalse(alreadyOpen)
        XCTAssertEqual(restored.engine.listLayers().map(\.id), [id])
        XCTAssertEqual(try GebcoEvidence.read(restored.engine, layer: id), evidence)
        let reopened = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: XCTUnwrap(restored.engine.layerSource(layerId: id)))
        XCTAssertEqual(reopened, report)
        let second = root.appending(path: "reopened-coast.tif")
        try restored.engine.catalogExportGebco(layerId: id, path: second.path)
        XCTAssertEqual(try Data(contentsOf: first), try Data(contentsOf: second))
    }

    @MainActor
    private func capture(_ window: NSWindow, root: URL, name: String) async throws {
        try await Task.sleep(for: .milliseconds(500))
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
    }
}
