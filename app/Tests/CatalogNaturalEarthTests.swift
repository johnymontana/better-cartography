// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct CatalogNaturalEarthTests {
    @Test func nativeComparisonUsesTheSharedFixtures() throws {
        struct Fixture: Decodable {
            let request: CatalogNaturalEarthRequest
            let suggested: Int?
            let selected: Int?
            let datasetId: String?
            let edition: String?
            let unavailable: String?
            let refused: Bool?
        }
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let file = root.appendingPathComponent("testdata/natural-earth-examples/scales.json")
        let fixtures = try CatalogJSON.decoder.decode([Fixture].self, from: Data(contentsOf: file))
        let engine = Engine()
        let before = engine.revision()
        for fixture in fixtures {
            if fixture.refused == true {
                #expect(throws: (any Error).self) { try CatalogNaturalEarthComparison.read(engine, fixture.request) }
                continue
            }
            let result = try CatalogNaturalEarthComparison.read(engine, fixture.request)
            #expect(result.recommendedMillions == fixture.suggested)
            #expect(result.selectedMillions == fixture.selected)
            #expect(result.selected?.datasetId == fixture.datasetId)
            #expect(result.selected?.edition == fixture.edition)
            if let reason = fixture.unavailable {
                #expect(result.selected?.unavailable?.contains(reason) == true)
                #expect(result.selected?.packId == nil)
            }
        }
        #expect(engine.revision() == before && engine.jobList().isEmpty)
    }

    @Test func worldSheetKeepsBothPolesAndRequiresACompatibleProjection() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        let world = CatalogGeographicBounds(west: -180, south: -90, east: 180, north: 90)
        model.chooseArea(.typedBounds(bounds: world))
        model.clip = false
        model.select("natural-earth.ne_110m_rivers_lake_centerlines")
        await model.settle()
        #expect(model.plan?.area.sourceCrs == "EPSG:3857")
        #expect(!model.canAdd && model.add() == nil && launcher.planIds.isEmpty)
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        model.replan()
        await model.settle()
        #expect(model.plan?.area.sourceCrs == "EPSG:4326")
        #expect(model.plan?.area.bounds == world)
        #expect(model.canAdd && model.add() == "job-1")
    }

    @Test func changingViewpointCannotAddThePreviousCountriesPlan() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: document.engine, launcher: launcher)
        let mid = "natural-earth.ne_50m_admin_0_countries"
        model.select(mid)
        await model.settle()
        #expect(model.earth.boundary == "de_facto" && model.canAdd)
        model.earth.boundary = "united_kingdom"
        #expect(!model.canAdd && model.add() == nil && launcher.planIds.isEmpty)
        let descriptor = try #require(model.descriptor?.naturalEarth)
        let result = try CatalogNaturalEarthComparison.read(document.engine, model.earth.request(for: descriptor))
        let british = try #require(result.choices.first(where: { $0.scaleMillions == 10 })?.datasetId)
        model.select(british)
        await model.settle()
        #expect(model.earth.boundary == "united_kingdom" && model.canAdd)
        model.chooseArea(.typedBounds(bounds: .init(west: -9, south: 48, east: 2, north: 60)))
        await model.settle()
        #expect(model.plan?.datasetId == british && model.earth.boundary == "united_kingdom")
        #expect(model.add() == "job-1")
        #expect(launcher.planJSONs == [try #require(model.planJSON)])
    }
}
