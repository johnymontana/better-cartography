// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Testing

@MainActor
struct CatalogACSTests {
    @Test func repeatedBoundaryNamesRemainDistinctAtTheStartOfThePicker() {
        let name = "Counties · 2024 · Cartographic Boundary · 1∶20,000,000"
        let first = CatalogACSStatus.Target(layerId: "12345678-abcd", name: name)
        let second = CatalogACSStatus.Target(layerId: "87654321-abcd", name: name)
        #expect(first.choice.hasPrefix("12345678") && second.choice.hasPrefix("87654321"))
        #expect(first.choice.contains(name) && second.choice.contains(name))
    }

    @Test func acsMetadataAndSelectionAreOfflineAndBoundToTheChosenBoundary() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        model.chooseArea(.typedBounds(bounds: .init(west: -88.6, south: 30, east: -84.7, north: 35.2)))
        model.browse(.acs)
        await model.settle()
        let plan = try #require(model.acs.status?.plan)
        #expect(plan.key.contains("01001") && plan.variable.margin == "B01003_001M")
        #expect(plan.variable.estimateAnnotation == "B01003_001EA")
        #expect(plan.variable.marginAnnotation == "B01003_001MA")
        #expect(plan.notice.contains("Census Bureau Data API"))
        #expect(model.plan?.datasetId == plan.request.boundaryId)
        #expect(model.acs.target.isEmpty && model.acs.preview == nil)
        var next = plan.request
        next.boundaryId = "census.county-2024-5m"
        model.chooseACS(next)
        next.boundaryId = "census.state-2024-20m"
        next.estimate = "B01001_026E"
        next.denominator = "B01001_001E"
        next.comparisonEndYear = 2023
        model.chooseACS(next)
        await model.settle()
        let updated = try #require(model.acs.status?.plan)
        #expect(updated.request == next && updated.overlaps)
        #expect(updated.denominator?.margin == "B01001_001M")
        #expect(model.plan?.datasetId == next.boundaryId)
        #expect(launcher.planIds.isEmpty && document.engine.jobList().isEmpty)
    }

    @Test func acsChipFiltersToCompatibleBoundariesBeforePaging() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogSearchModel(document: document, client: document.engine,
                                       launcher: RecordingLauncher(), pageSize: 2)
        model.browse(.census)
        model.apply(CatalogFilterChip(kind: .data, value: "ACS five-year", editable: true))
        await model.settle()
        #expect(model.choosingACS && !model.canLoadNextPage && model.visibleHits.isEmpty)
        #expect(model.selectedDatasetId == model.acs.request.boundaryId)
        model.query = "county"
        model.search()
        await model.settle()
        #expect(!model.choosingACS && model.canLoadNextPage && model.visibleHits.count == 2)
        model.nextPage()
        await model.settle()
        #expect(!model.canLoadNextPage && model.visibleHits.count == 3)
        #expect(model.visibleHits.allSatisfy(CatalogCollection.acs.contains))
    }

    @Test func acsRefusesMismatchedVintageAndUnauthorizedRetrieval() throws {
        let engine = Engine()
        var request = CatalogACSRequest()
        let input = try CatalogJSON.encodeText(request)
        #expect(throws: (any Error).self) {
            try engine.catalogAcsPreview(requestJson: input, layerId: "missing", example: false,
                                         authorize: false, control: ServiceDescribeControl())
        }
        request.boundaryId = "census.county-2025-20m"
        let wrong = try CatalogJSON.encodeText(request)
        #expect(throws: (any Error).self) { try engine.catalogAcsDescribe(requestJson: wrong) }
        #expect(engine.jobList().isEmpty)
    }
}
