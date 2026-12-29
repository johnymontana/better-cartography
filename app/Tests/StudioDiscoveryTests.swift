// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioDiscoveryTests {
    @Test func changingTheComparisonCannotRedisplayEarlierColumnsOrEstimates() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let compare = CatalogCompareModel(document: doc, client: doc.engine)
        #expect(compare.add("copernicus.glo-30"))
        #expect(compare.add("aws.terrain-tiles"))
        compare.compare(area: .mapExtent)
        compare.remove("aws.terrain-tiles")
        await compare.settle()
        #expect(compare.comparison == nil && !compare.isComparing && !compare.isPresented)
        #expect(compare.add("usgs.3dep-1as"))
        compare.compare(area: .mapExtent)
        await compare.settle()
        let first = try #require(compare.comparison)
        #expect(first.entries.map(\.datasetId) == compare.selection)
        compare.compare(area: .mapExtent)
        #expect(compare.comparison == nil)
        compare.clear()
        await compare.settle()
        #expect(compare.comparison == nil && compare.selection.isEmpty)
        #expect(doc.engine.jobList().isEmpty)
    }

    @Test func compareUsesOnlyTheMatchingReleaseForTheVerticalReference() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let compare = CatalogCompareModel(document: doc, client: doc.engine)
        let id = "copernicus.glo-30"
        let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: doc.engine.catalogDescribe(datasetId: id))
        let elevation = try #require(descriptor.elevation)
        #expect(compare.add(id, source: descriptor))
        #expect(compare.add("aws.terrain-tiles", source: descriptor))
        compare.compare(area: .mapExtent)
        await compare.settle()
        let columns = try #require(compare.comparison?.entries)
        let first = try #require(columns.first)
        var revised = first
        revised.release.id = "another release"
        #expect(compare.verticalReference(first).contains(elevation.verticalReference))
        #expect(compare.verticalReference(revised).hasPrefix("Unknown"))
        #expect(compare.verticalReference(try #require(columns.last)).hasPrefix("Unknown"))
    }

    @Test func editingPlaceTextInvalidatesResultsWithoutSendingAnotherName() async {
        let spy = SpyPlaceSearch()
        let search = PlaceSearchModel(service: spy)
        search.query = "Jackson"
        search.search()
        search.query = "Tetons"
        await search.settle()
        #expect(search.state == .idle)
        #expect(!spy.requests.contains("Tetons"))
        search.query = "Jackson"
        search.search()
        await search.settle()
        guard case .results = search.state else { Issue.record("Missing place matches"); return }
        search.query = ""
        #expect(search.state == .idle)
    }

    @Test func areaChangeImmediatelyDisablesTheOldAcquisition() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let model = CatalogSearchModel(document: doc, client: doc.engine,
                                       launcher: EngineCatalogAcquisitionLauncher(engine: doc.engine))
        model.select("copernicus.glo-30")
        await model.settle()
        let plan = try #require(model.plan)
        let place = try #require(StubPlaceSearch.jacksons("Jackson").first)
        model.choosePlace(place)
        #expect(model.isPlanning && !model.canAdd)
        #expect(model.planJSON == nil)
        await model.settle()
        let revised = try #require(model.plan)
        #expect(revised.planId != plan.planId)
        #expect(doc.engine.jobList().isEmpty)
    }
}
