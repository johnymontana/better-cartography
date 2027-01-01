// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct CatalogBoundaryTests {
    @Test func namedRestrictionsAndCommercialUseReachBoundaryReview() {
        #expect(CatalogComposerRoute.query(from: "Find US state boundaries for a commercial map") == nil)
        #expect(CatalogComposerRoute.query(from: "Add data: GADM") == nil)
        #expect(CatalogComposerRoute.query(from: "Find gbOpen") == "gbOpen")
        #expect(CatalogComposerRoute.query(from: "Find “GADM”") == "“GADM”")
    }

    @Test func namedGADMStaysBlockedWhenOpeningACommercialProposal() async throws {
        typealias Edition = CatalogBoundaryEdition
        let document = MapDocument()
        defer { document.close() }
        let revision = document.engine.revision()
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        func proposal(_ text: String) throws -> CatalogProposalValue {
            let request = #"{"text":"\#(text)","area":{"kind":"typed_bounds","bounds":{"west":-106,"south":39,"east":-104,"north":41}}}"#
            return try CatalogJSON.decode(CatalogProposalValue.self, from: document.engine.catalogPropose(requestJson: request))
        }
        let eligible = try proposal("US state boundaries for a commercial map")
        #expect(eligible.candidates.map(\.datasetId) == [Edition.full, Edition.simplified])
        for choice in eligible.candidates {
            let edition = try #require(choice.boundary)
            #expect(choice.acquirable && edition.level == "ADM1" && edition.year == 2018)
            #expect(edition.viewpoint == .census && edition.credit?.contains("geoBoundaries") == true)
        }
        let restricted = try proposal("GADM US state boundaries for a commercial map")
        #expect(restricted.candidates.map(\.datasetId) == [Edition.restricted, Edition.simplified])
        CatalogPlanProposal.apply(restricted, to: model)
        await model.settleInterpretation()
        #expect(model.areaKind == restricted.areaRequest)
        #expect(Set(model.visibleHits.map(\.datasetId)) == [Edition.restricted, Edition.simplified])
        #expect(model.plan?.planId == restricted.candidates.first?.planId)
        #expect(model.descriptor?.unavailable?.contains("permission") == true)
        #expect(!model.canRecordServiceLicence && !model.canAdd && model.add() == nil)
        model.reviewAlternative(Edition.simplified)
        #expect(!model.canAdd)
        await model.settle()
        #expect(model.canAdd && model.plan?.planId == restricted.candidates.last?.planId)
        // Full geometry falls outside the proposal's pinned pair.
        model.reviewAlternative(Edition.full)
        #expect(!model.canAdd)
        await model.settle()
        #expect(model.visibleHits.map(\.datasetId) == [Edition.full])
        #expect(model.canAdd && model.plan?.planId == eligible.candidates.first?.planId)
        #expect(model.areaKind == restricted.areaRequest)
        #expect(launcher.planIds.isEmpty && document.engine.jobList().isEmpty)
        #expect(document.engine.revision() == revision)
    }

    @Test func gbOpenComparisonAndRestrictedGADMMatchTheEngine() async throws {
        let document = MapDocument()
        defer { document.close() }
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let file = root.appendingPathComponent("testdata/boundary-examples/usa-adm1.json")
        let fixture = try CatalogJSON.decoder.decode(CatalogCompareRequest.self, from: Data(contentsOf: file))
        let comparison = CatalogCompareModel(document: document, client: document.engine)
        let revision = document.engine.revision()
        comparison.compareUSStates(area: fixture.area)
        await comparison.settle()
        let reply = try #require(comparison.comparison)
        #expect(reply.entries.map(\.datasetId) == fixture.datasetIds)
        #expect(reply.entries.map(\.acquirable) == [true, true, false])
        let first = try #require(reply.entries[0].boundary)
        #expect(first.geometry == .full && first.identity == "shapeID" && first.parent == "shapeGroup")
        #expect(first.year == 2018 && first.buildDate == "2026-11-06")
        #expect(reply.entries[1].boundary?.geometry == .simplified)
        #expect(reply.entries[2].boundary?.identity == "GID_1")
        #expect(reply.entries[2].boundary?.year == nil)
        let fields = CatalogCompareView.rows(reply)
        #expect(fields.prefix(2).map { $0.title } == ["Source", "Commercial use"])
        let rows = Dictionary(uniqueKeysWithValues: fields.map { ($0.title, $0.values) })
        #expect(rows["Credit"]?[0].contains("www.geoboundaries.org") == true)
        #expect(rows["Commercial use"]?[2].contains("permission") == true)
        #expect(rows["Commercial use"]?[2].contains("gbOpen") == true)
        #expect(revision == document.engine.revision() && document.engine.jobList().isEmpty)
    }

    @Test func gbOpenViewpointAndClippingAreReviewedBeforeAdd() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let search = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        search.browse(.administrativeBoundaries)
        await search.settle()
        #expect(Set(search.visibleHits.map(\.datasetId)) == Set(CatalogBoundaryEdition.editions))
        search.select(CatalogBoundaryEdition.full)
        await search.settle()
        #expect(search.descriptor?.boundary?.viewpoint == .census && search.canAdd)
        search.select(CatalogBoundaryEdition.restricted)
        #expect(!search.canAdd)
        await search.settle()
        #expect(search.descriptor?.boundary?.viewpoint == .gadm)
        #expect(search.add() == nil && launcher.planIds.isEmpty)
        search.select(CatalogBoundaryEdition.simplified)
        search.chooseTypedBounds(.init(west: -106, south: 39, east: -104, north: 41))
        search.areaRule = .clip
        await search.settle()
        #expect(search.descriptor?.boundary?.geometry == .simplified)
        #expect(search.plan?.areaRule == .clip && search.canAdd)
        #expect(search.plan?.attribution?.contains("geoBoundaries") == true)
        #expect(launcher.planIds.isEmpty && document.engine.jobList().isEmpty)
        #expect(search.add() == "job-1")
        #expect(launcher.planJSONs == [try #require(search.planJSON)])
    }
}
