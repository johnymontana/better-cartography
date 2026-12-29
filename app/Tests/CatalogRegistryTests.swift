// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

struct CatalogRegistryTests {
    @Test func unknownEvidenceDoesNotImplySuccess() throws {
        let json = """
        {"active":{"version":2,"identity":{"product":"overture.buildings","edition":"old"},
        "checks":{"metadata":{"checked_at":101,"state":"verified"},"sample_asset":{"checked_at":102,"state":"retired"},"export":null},
        "replacement_edition":"new"},"candidate":null,"can_rollback":true,"trusted":true,"fallback":false,"review_id":"review"}
        """
        let report = try CatalogRegistryReview.decode(json)
        #expect(report.active.checks.metadata?.state == "verified")
        #expect(report.active.checks.sampleAsset?.state == "retired")
        #expect(report.active.checks.export == nil)
        #expect(report.active.replacementEdition == "new")
    }

    @Test func readAndReviewUseTheSameProduct() throws {
        let engine = Engine()
        let id = "overture.buildings"
        let cached = try engine.catalogRegistryStatus(datasetId: id)
        let review = try engine.catalogRegistryReview(datasetId: id, file: nil, approval: nil)
        #expect(cached == review)
        let report = try CatalogRegistryReview.decode(cached)
        #expect(report.active.identity.product == id)
        #expect(throws: (any Error).self) { try engine.catalogRegistryStatus(datasetId: "unknown.product") }
    }
}
