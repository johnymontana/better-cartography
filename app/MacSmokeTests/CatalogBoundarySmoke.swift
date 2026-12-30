// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

/// Tetons compares the real bundled editions. Only this disposable document
/// substitutes one fictional multipart unit for the full gbOpen download.
final class CatalogBoundarySmoke: XCTestCase {
    @MainActor
    func testCompareAndAddClippedSyntheticBoundary() async throws {
        guard Bundle.main.bundleIdentifier?.hasPrefix("com.bettercartography.smoke.") == true,
              NSApp.delegate is AppDelegate else { return XCTFail("Expected isolated smoke host") }
        let path = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let root = URL(fileURLWithPath: path, isDirectory: true)
        let journey = Journey(root: root)
        let text = try String(contentsOf: root.appending(path: "fixture-port"), encoding: .utf8)
        let port = try XCTUnwrap(UInt16(text.trimmingCharacters(in: .whitespacesAndNewlines)))
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        try engine.installBoundarySmoke(port: port)
        _ = try engine.setCrs(crs: "EPSG:4326")
        engine.setJobJournalDirectory(path: root.appending(path: "boundary-jobs").path)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        document.showWindows()
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        window.setContentSize(NSSize(width: 1440, height: 1040))
        document.catalogJobs.attach()
        let model = try XCTUnwrap(controller.catalogWorkspace?.model)
        model.interpreter = nil
        controller.showCatalog()
        XCTAssertTrue(controller.isCatalogVisible)
        let revision = engine.revision()
        let area = CatalogAreaKind.typedBounds(bounds: .init(west: -99.5, south: 34.5, east: -97.5, north: 35.5))
        model.browse(.administrativeBoundaries)
        model.chooseArea(area)
        await model.settle()
        let full = CatalogBoundaryEdition.full
        let restricted = CatalogBoundaryEdition.restricted
        XCTAssertEqual(Set(model.visibleHits.map(\.datasetId)), [full, restricted])
        let compare = try XCTUnwrap(controller.catalogWorkspace?.compare)
        XCTAssertTrue(compare.add(full))
        XCTAssertTrue(compare.add(restricted))
        compare.compare(area: model.areaKind)
        await compare.settle()
        let report = try XCTUnwrap(compare.comparison, compare.error ?? "Missing USA ADM1 comparison")
        XCTAssertEqual(report.entries.map(\.datasetId), [full, restricted])
        XCTAssertEqual(report.entries.map(\.acquirable), [true, false])
        try await journey.wait("Boundary comparison") { window.attachedSheet?.isVisible == true }
        compare.clear()
        try await journey.wait("Dismiss boundary comparison") { window.attachedSheet == nil }
        window.setContentSize(NSSize(width: 1440, height: 1040))

        model.select(restricted)
        await model.settle()
        guard model.descriptor?.boundary?.viewpoint == .gadm, model.plan?.acquirable == false,
              !model.canAdd else { return XCTFail("Expected the GADM refusal") }
        XCTAssertNil(model.add())
        model.reviewAlternative(full)
        model.clip = true
        model.areaRule = .clip
        let name = "Synthetic gbOpen · Example Islands"
        model.layerName = name
        await model.settle()
        let plan = try XCTUnwrap(model.plan, model.planError ?? "Missing gbOpen plan")
        let edition = try XCTUnwrap(model.descriptor?.boundary)
        let pin = try XCTUnwrap(model.descriptor?.pinnedAssets.first)
        let digest = "432c4928717940d15d2e705ff1b1c9dbbeadbca3957f9eb6024443a064383715"
        guard plan.datasetId == full, plan.release.id == "synthetic-usa-adm1-v1",
              edition.geometry == .full, edition.viewpoint == .census, edition.level == "ADM1",
              plan.clip, plan.areaRule == .clip, plan.area.kind == area,
              plan.credential == .none, plan.connectionScope == nil,
              plan.destination.destinationHost == "127.0.0.1:\(port)",
              pin.location == "http://127.0.0.1:\(port)/gbopen/multipart.geojson",
              pin.sha256 == digest, pin.bytes == 418 else {
            return XCTFail("Expected the anonymous, clipped, synthetic gbOpen fixture")
        }
        let credit = try XCTUnwrap(edition.credit)
        XCTAssertTrue(credit.contains("www.geoboundaries.org"))
        XCTAssertEqual(plan.attribution, credit)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertTrue(engine.jobList().isEmpty && engine.listLayers().isEmpty)
        XCTAssertTrue(model.canAdd, model.addDisabledReason ?? "gbOpen Add is disabled")
        let job = try XCTUnwrap(model.add(), model.addError ?? "gbOpen Add did not start")
        try await journey.wait("gbOpen Add") { document.catalogJobs.last?.id == job }
        let record = try XCTUnwrap(document.catalogJobs.last)
        XCTAssertEqual(record.state, .completed, record.diagnostic ?? "")
        XCTAssertEqual(engine.jobList().map(\.id), [job])
        XCTAssertEqual(engine.revision(), revision + 1)
        let status = try CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: plan.planId))
        let delivery = try XCTUnwrap(status.verifiedDelivery(plan: plan.planId, job: job, role: full,
            revision: engine.revision(), acceptedJobs: [], reviewedTransfer: plan.transfer))
        XCTAssertEqual(status.attempt?.usage.observedBodyBytes, 418)
        let id = delivery.layerId
        XCTAssertEqual(engine.listLayers().map(\.id), [id])
        let raw = try XCTUnwrap(engine.layerSource(layerId: id))
        let source = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: raw)
        let snapshot = source.snapshot
        XCTAssertEqual(source.layerName, name)
        XCTAssertEqual(source.attributionText, credit)
        XCTAssertEqual(snapshot.datasetId, full)
        XCTAssertEqual(snapshot.planId, plan.planId)
        XCTAssertEqual(snapshot.release, plan.release)
        XCTAssertEqual(snapshot.licence, plan.licence)
        XCTAssertEqual(snapshot.featureKey?.column, "shapeID")
        XCTAssertEqual(snapshot.completeness, .complete)
        XCTAssertEqual(snapshot.deliveredCount, 1)
        XCTAssertEqual(snapshot.resolvedAssets.map(\.location), [pin.location])
        XCTAssertEqual(snapshot.resolvedAssets.first?.sha256, digest)
        XCTAssertTrue(snapshot.transformations.contains("cut features to the area"))
        // Both parts survive at opposite sides. The southern limit is the
        // feature's edge at 35°, not the requested bound at 34.5°.
        XCTAssertEqual(snapshot.deliveredArea, CatalogGeographicBounds(west: -99.5, south: 35, east: -97.5, north: 35.5))
        let row = try engine.queryTable(layerId: id, query: .init(offset: 0, limit: 1, sort: nil,
            filter: "shapeID = 'demo-01' AND shapeName = 'Example Islands' AND shapeGroup = 'USA' "
                + "AND shapeType = 'ADM1' AND shapeISO = 'US-ZZ' AND disputed = 'Example claim'"))
        XCTAssertEqual(row.total, 1)
        await model.settle()
        try await journey.wait("Synthetic gbOpen layer and completed job in Catalog") {
            document.state.layers.map(\.id) == [id] &&
                document.catalogJobs.cardRecord(for: model.selectedDatasetId)?.id == job
        }
        try await Task.sleep(for: .milliseconds(350))
        try journey.capture(window, "catalog-gbopen-add")
    }
}
