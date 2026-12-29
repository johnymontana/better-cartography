// Better Cartography — proprietary, see app/LICENSE.
import Testing

@MainActor
struct CatalogSwissTests {
    @Test func findKeepsSurveySpacingAndQuotedDatasetSearchSeparate() {
        #expect(CatalogComposerRoute.query(from: "Find half-metre Alpine terrain") == nil)
        #expect(CatalogComposerRoute.query(from: "Find swissALTI3D 2m 2024") == nil)
        #expect(CatalogComposerRoute.query(from: "Find swissALTI3D") == "swissALTI3D")
        #expect(CatalogComposerRoute.query(from: "Find “half-metre Alpine terrain”") == "“half-metre Alpine terrain”")
    }

    @Test func offlineSurveyPinsBothTilesAndOnlyAddStartsTheReviewedPlan() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: client, launcher: launcher)
        let revision = document.engine.revision()
        model.select(CatalogSwissSurvey.dataset)
        model.chooseArea(CatalogSwissSurvey.matterhorn)
        await model.settle()
        let plan = try #require(model.plan)
        let survey = try #require(plan.serviceOptions?.survey)
        #expect(survey.choice.spacing == "0.5" && survey.choice.year == 2024)
        #expect(survey.tiles.map(\.cell.east) == [2616, 2617])
        #expect(!survey.searched && survey.gaps.isEmpty && model.canAdd)
        #expect(plan.requestedDetail?.contains("LN02") == true)
        model.chooseSurvey(.init(year: 2022, spacing: "2"))
        #expect(!model.canAdd)
        await model.settle()
        #expect(model.plan?.serviceOptions?.survey?.gaps.count == 2)
        #expect(!model.canAdd && model.add() == nil)
        model.chooseSurvey(.init(year: 2024, spacing: "2"))
        await model.settle()
        let second = try #require(model.plan)
        #expect(plan.planId != second.planId && model.canAdd)
        #expect(document.engine.revision() == revision && launcher.planIds.isEmpty)
        #expect(model.add() == "job-1")
        #expect(launcher.planIds == [second.planId])
        #expect(launcher.planJSONs.first == model.planJSON)
        model.chooseArea(.typedBounds(bounds: .init(west: 1, south: 1, east: 2, north: 2)))
        await model.settle()
        #expect(!model.canAdd && model.add() == nil)
    }
}
