// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct CatalogTerrainTests {
    private let area = CatalogAreaKind.typedBounds(bounds: .init(west: 7.52, south: 46.10, east: 7.62, north: 46.22))

    /// Same request, including the ground-only refusal, as the CLI and UniFFI.
    @Test func comparisonMatchesOfflineTerrainContract() throws {
        let engine = Engine()
        let revision = engine.revision()
        let preferences = CatalogTerrainPreferences(limitMiB: 32, zoom: 11, requireKnownDatum: true)
        var request = CatalogTerrainRequest(area: area, preferences: preferences, revision: revision)
        let comparison = try request.compare(using: engine)
        #expect(comparison.maxDownloadBytes == 33_554_432)
        #expect(comparison.choices.map(\.datasetId) == ["copernicus.glo-30", "copernicus.glo-90", "aws.terrain-tiles"])
        let inputs = WorkflowData(requested: [.elevation], revision: revision, area: area, crs: "EPSG:4326")
        #expect(comparison.choices.allSatisfy { inputs.needs($0.datasetId) })
        #expect(inputs.needs("usgs.3dep-1as"))
        #expect(!inputs.needs("stac.sentinel-2-l2a-01fccd95"))
        #expect(comparison.recommendedDatasetId == "copernicus.glo-30")
        #expect(comparison.choices.prefix(2).allSatisfy {
            $0.eligible && $0.surface == "dsm" && $0.verticalReference == "EGM2008" && $0.tiles == 1
        })
        let tiles = try #require(comparison.choices.last)
        #expect(tiles.zoom == 11 && !tiles.eligible)
        #expect(tiles.reasons.contains { $0.contains("vertical reference") })
        request.bareEarth = true
        let refused = try request.compare(using: engine)
        #expect(refused.recommendedDatasetId == nil)
        #expect(refused.choices.allSatisfy { !$0.eligible && !$0.reasons.isEmpty })
        request.area = .typedBounds(bounds: .init(west: 130, south: 65.02, east: -179.98, north: 65.03))
        #expect(throws: (any Error).self) { try request.compare(using: engine) }
        #expect(engine.revision() == revision && engine.jobList().isEmpty)
    }

    @Test func surveyElevationRequiresCompleteCoverageOfTheRequestedArea() throws {
        let reference = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: LayerSourceTextTests.reportJSON).snapshot
        let area = reference.requestedArea
        let inputs = WorkflowData(requested: [.elevation], revision: area.frozenAtRevision, area: area.kind, crs: area.sourceCrs)
        #expect(!inputs.needs("natural-earth.ne_50m_shaded_relief"))
        #expect(!inputs.needs("gebco.2026-surface-tid"))
        for datasetID in [CatalogSeamlessTile.dataset, CatalogSwissSurvey.dataset] {
            var source = reference
            source.datasetId = datasetID
            #expect(inputs.needs(datasetID))
            #expect(!CatalogTerrainOptions.includes(datasetID))
            #expect(inputs.accepts(source, role: .elevation))
            #expect(!inputs.accepts(source, role: .trails))
            source.completeness = .partial(missing: "Missing survey cells")
            #expect(!inputs.accepts(source, role: .elevation))
            source.completeness = .unknown(reason: "Coverage not verified")
            #expect(!inputs.accepts(source, role: .elevation))
            source.completeness = .complete
            source.requestedArea.sourceExtent.minX -= 1
            #expect(!inputs.accepts(source, role: .elevation))
        }
    }

    @Test func reviewBindsAreaZoomAndBudgetBeforeAdd() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        model.chooseArea(area)
        model.terrainPreferences.zoom = 11
        let request = model.terrainRequest
        let options = try request.compare(using: document.engine)
        model.reviewTerrain(options, request: request, datasetId: "aws.terrain-tiles")
        await model.settle()
        let plan = try #require(model.plan)
        #expect(plan.zoom == 11 && plan.transfer?.maxDownloadBytes == 33_554_432)
        #expect(model.canAdd && launcher.planIds.isEmpty)
        model.terrainPreferences.limitMiB = 1
        #expect(!model.canAdd)
        model.reviewTerrain(options, request: request, datasetId: "copernicus.glo-30")
        await model.settle()
        #expect(model.selectedDatasetId == "aws.terrain-tiles" && !model.canAdd)
        model.terrainPreferences.limitMiB = 32
        model.chooseTypedBounds(.init(west: 179.98, south: 65.02, east: -179.98, north: 65.03))
        let split = model.terrainRequest
        let crossing = try split.compare(using: document.engine)
        #expect(crossing.parts.count == 2)
        model.reviewTerrain(crossing, request: split, datasetId: "copernicus.glo-30", part: 1)
        await model.settle()
        #expect(model.plan?.area.bounds.west == -180)
        #expect(model.terrainCrossing == split.area && model.plan?.zoom == nil)
        #expect(model.canAdd && launcher.planIds.isEmpty)
        let reviewed = try #require(model.planJSON)
        #expect(model.add() == "job-1")
        #expect(launcher.planJSONs == [reviewed])
    }
}
