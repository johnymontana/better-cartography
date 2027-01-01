// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing

@MainActor
struct CatalogCensusTests {
    @Test func censusComparisonSelectsTheReviewedYearAndScaleOnly() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        model.chooseArea(.typedBounds(bounds: .init(west: -86.70, south: 32.47, east: -86.65, north: 32.51)))
        model.browse(.census)
        await model.settle()
        let review = try #require(model.censusReview)
        #expect(review.availableYears == [2026, 2025, 2024])
        #expect(review.choices.map(\.product) == ["tiger", "500k", "5m", "20m"])
        #expect(!review.tableCompatible && review.statistics.contains("01001"))
        model.select("census.county-2025-20m")
        await model.settle()
        #expect(model.plan?.datasetId == "census.county-2025-20m")
        #expect(model.descriptor?.featureKey?.column == "GEOID")
        let prior = model.plan?.planId
        model.reviewCensus(level: "state", year: 2024)
        #expect(!model.canAdd && model.planJSON == nil)
        model.reviewCensus(level: "county", year: 2026)
        await model.settle()
        #expect(model.censusReview?.choices.count == 1)
        #expect(model.plan?.datasetId == "census.county-2026-tiger")
        #expect(launcher.planIds.isEmpty && prior != model.plan?.planId)
        model.chooseArea(.typedBounds(bounds: .init(west: 13, south: 52, east: 14, north: 53)))
        await model.settle()
        #expect(!model.canAdd && model.add() == nil)
        #expect(launcher.planIds.isEmpty)
    }

    @Test func censusChipReplacesPagedSearchAndLimitsLaterQueries() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogSearchModel(document: document, client: document.engine,
                                       launcher: RecordingLauncher(), pageSize: 2)
        model.browse(.naturalEarth)
        await model.settle()
        #expect(model.canLoadNextPage)
        model.nextPage()
        model.apply(CatalogFilterChip(kind: .data, value: "US Census", editable: true))
        await model.settle()
        #expect(model.comparingCensus && !model.canLoadNextPage && model.visibleHits.isEmpty)
        #expect(model.selectedDatasetId == "census.county-2025-tiger")
        model.query = "county"
        model.search()
        await model.settle()
        #expect(!model.comparingCensus && model.canLoadNextPage && model.visibleHits.count == 2)
        #expect(model.visibleHits.allSatisfy(CatalogCollection.census.contains))
    }

    @Test func censusRefusesIncompatibleVintageAndUnavailableScale() throws {
        let engine = Engine()
        let table = CatalogCensusRequest.Table(level: "county", vintage: 2024, geoidTextWidth: 5, hasMeasure: true)
        for request in [CatalogCensusRequest(level: "county", vintage: 2025, product: "20m", table: table),
                        CatalogCensusRequest(level: "county", vintage: 2026, product: "500k")] {
            let json = try CatalogJSON.encodeText(request)
            #expect(throws: (any Error).self) { try engine.catalogCensusReview(requestJson: json) }
        }
        #expect(engine.jobList().isEmpty)
    }
}
