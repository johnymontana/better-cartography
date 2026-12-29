// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
import Synchronization

private final class TransferLauncher: CatalogAcquisitionLauncher {
    let availability = CatalogAcquisitionAvailability.available
    private let ids = Mutex<[String]>([])
    var planIds: [String] { ids.withLock { $0 } }

    func run(planJson: String, planId: String) throws -> String {
        ids.withLock { values in
            values.append(planId)
            return "job-\(values.count)"
        }
    }
}

@MainActor @Suite(.serialized)
struct StudioTransferTests {
    @Test func changedAndSupersededOffersCannotStartTransfers() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let launcher = TransferLauncher()
        let model = CatalogSearchModel(document: doc, client: doc.engine, launcher: launcher)
        model.select("natural-earth.ne_110m_admin_0_countries")
        await model.settle()
        let original = try #require(model.offer())
        model.layerName = "New request"
        #expect(model.confirm(original) == nil)
        await model.settle()
        #expect(model.confirm(original) == nil)
        #expect(launcher.planIds.isEmpty)
        let offer = try #require(model.offer())
        #expect(model.confirm(offer) == "job-1")
        #expect(model.confirm(offer) == nil)
        #expect(model.offer() == nil)
        #expect(doc.catalogJobs.transfers["job-1"]?.plan == offer.plan)
        #expect(launcher.planIds == [offer.plan.planId])
        model.select("copernicus.glo-30")
        await model.settle()
        #expect(doc.catalogJobs.transfer(for: model.plan?.datasetId) == nil)
        let stop = JobRecord(id: "job-1", kind: .import, operationId: "catalog.acquisition.run",
                             idempotencyKey: offer.plan.planId, label: "Adding", state: .cancelled,
                             cancelRequested: true, progress: nil, outputs: [], resultJson: nil,
                             diagnostic: nil, recoveryDirectory: nil)
        doc.studioActivity.receive(stop, sequence: 1)
        guard case .dataset(let input) = doc.studioActivity.review(for: stop.id) else {
            Issue.record("Missing review inputs")
            return
        }
        model.review(input)
        await model.settle()
        let retry = try #require(model.offer())
        #expect(retry.plan.layerName == "New request")
        #expect(retry.plan.area.bounds == offer.plan.area.bounds)
        #expect(launcher.planIds.count == 1)
        #expect(model.confirm(retry) == "job-2")
        #expect(doc.catalogJobs.transfer(for: retry.plan.datasetId)?.id == "job-2")
        doc.catalogJobs.detach()
        #expect(doc.catalogJobs.transfers.isEmpty)
    }
}
