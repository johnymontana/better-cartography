// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing

/// Records every catalog call and forwards it to a real engine: the catalog
/// may call only the three offline inspections.
final class RecordingCatalogClient: CatalogEngineClient {
    enum Call: Equatable { case search(String), describe(String), plan(String), service(String), licence(String), stac(String) }
    private let engine: Engine
    private let recorded = Mutex<[Call]>([])
    private let failPlans: Bool
    init(engine: Engine = Engine(), failPlans: Bool = false) { self.engine = engine; self.failPlans = failPlans }
    var calls: [Call] { recorded.withLock { $0 } }

    func catalogSearch(requestJson: String) throws -> String {
        recorded.withLock { $0.append(.search(requestJson)) }
        return try engine.catalogSearch(requestJson: requestJson)
    }
    func catalogDescribe(datasetId: String) throws -> String {
        recorded.withLock { $0.append(.describe(datasetId)) }
        return try engine.catalogDescribe(datasetId: datasetId)
    }
    func catalogPlan(requestJson: String) throws -> String {
        recorded.withLock { $0.append(.plan(requestJson)) }
        if failPlans { throw EngineError.Failed(message: "/view_extent: the view is not one lon/lat rectangle") }
        return try engine.catalogPlan(requestJson: requestJson)
    }
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String {
        recorded.withLock { $0.append(.service(url)) }
        return try engine.catalogDescribeService(url: url, control: control)
    }
    func catalogSetServiceLicence(requestJson: String) throws -> String {
        recorded.withLock { $0.append(.licence(requestJson)) }
        return try engine.catalogSetServiceLicence(requestJson: requestJson)
    }
    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String {
        recorded.withLock { $0.append(.stac(requestJson)) }
        return try engine.catalogStacSearch(requestJson: requestJson, control: control)
    }
}

struct NotInThisBuildLauncher: CatalogAcquisitionLauncher {
    static let reason = "Add to Map is not in this build"
    var availability: CatalogAcquisitionAvailability { .notInThisBuild(Self.reason) }
    func run(planJson: String, planId: String) throws -> String { throw EngineError.Failed(message: Self.reason) }
}

final class RecordingLauncher: CatalogAcquisitionLauncher {
    private let runs = Mutex<[(json: String, id: String)]>([])
    var availability: CatalogAcquisitionAvailability { .available }
    var planJSONs: [String] { runs.withLock { $0.map(\.json) } }
    var planIds: [String] { runs.withLock { $0.map(\.id) } }
    func run(planJson: String, planId: String) throws -> String {
        runs.withLock { $0.append((planJson, planId)) }; return "job-1"
    }
}

@MainActor
struct CatalogSearchModelTests {
    private func model(_ client: RecordingCatalogClient, launcher: any CatalogAcquisitionLauncher = NotInThisBuildLauncher())
        -> (CatalogSearchModel, MapDocument) {
        let document = MapDocument()
        return (CatalogSearchModel(document: document, client: client, launcher: launcher), document)
    }

    @Test func searchSelectDescribesAndPlansOnceWithoutAnythingElse() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        let revision = document.engine.revision()
        model.query = "buildings"
        model.search()
        await model.settle()
        #expect(model.visibleHits.first?.datasetId == "overture.buildings")
        model.select("overture.buildings")
        await model.settle()
        #expect(model.descriptor?.id == "overture.buildings")
        #expect(model.plan?.datasetId == "overture.buildings")
        #expect(model.plan?.area.frozenAtRevision == revision)
        let calls = client.calls
        #expect(calls.count == 3)
        guard calls.count == 3 else { return }
        if case .search(let json) = calls[0] { #expect(json.contains(#""text":"buildings""#)) } else { Issue.record("\(calls[0])") }
        #expect(calls[1] == .describe("overture.buildings"))
        if case .plan(let json) = calls[2] { #expect(json.contains(#""kind":"map_extent""#)) } else { Issue.record("\(calls[2])") }
        // An inspection commits nothing.
        #expect(document.engine.revision() == revision)

        // No blocker, but a launcher that cannot run: Add is disabled, with its words.
        #expect(!model.canAdd)
        #expect(model.addDisabledReason == NotInThisBuildLauncher.reason)
        #expect(model.add() == nil)

        // Choosing another area plans once more (and searches for its estimates).
        model.chooseCurrentView()
        await model.settle()
        let after = client.calls.dropFirst(3)
        #expect(after.filter { if case .plan = $0 { true } else { false } }.count == 1)
        #expect(after.allSatisfy { if case .describe = $0 { false } else { true } })
        if case .currentView = model.plan?.area.kind {} else { Issue.record("expected a current view plan") }

        // Editing another chip leaves the frozen view snapshot alone: no new plan.
        let snapshot = model.areaKind, before = client.calls.count
        var chips = model.chips
        chips[1].value = "roofs"
        model.chips = chips
        await model.settle()
        #expect(model.areaKind == snapshot)
        #expect(client.calls.dropFirst(before).allSatisfy { if case .search = $0 { true } else { false } })
        model.chips = model.chips
        await model.settle()
        #expect(client.calls.count == before + 1)
    }

    @Test func coverageOutlineIsTheAreaInsideTheWidenedImage() {
        let frame = CGSize(width: 480, height: 250)
        // A square area is grown sideways: it covers 250/480 of the width.
        let square = CatalogCoveragePreviewModel.fraction(areaWidth: 10, areaHeight: 10, frame: frame)
        #expect(abs(square.width - 250.0 / 480.0) < 1e-9 && square.height == 1)
        // A wide strip is grown vertically.
        let strip = CatalogCoveragePreviewModel.fraction(areaWidth: 40, areaHeight: 10, frame: frame)
        #expect(strip.width == 1 && abs(strip.height - (480.0 / 250.0) / 4) < 1e-9)
        // Exactly the frame's aspect fills it; nonsense falls back to the edge.
        #expect(CatalogCoveragePreviewModel.fraction(areaWidth: 480, areaHeight: 250, frame: frame) == CGSize(width: 1, height: 1))
        #expect(CatalogCoveragePreviewModel.fraction(areaWidth: 0, areaHeight: 1, frame: frame) == CGSize(width: 1, height: 1))
    }

    @Test func blockerIsTheDisabledReason() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.select("overture.land_cover")
        await model.settle()
        let reason = try #require(model.plan?.blockers.first?.reason)
        #expect(reason.hasPrefix("licence to check"))
        #expect(model.addDisabledReason == reason)
        #expect(!model.canAdd)
        // A whole-world map extent at z13 is far more than 1024 tiles: the
        // remedy is the reason, not a licence (#352 recorded its evidence).
        model.select("aws.terrain-tiles")
        await model.settle()
        #expect(model.addDisabledReason?.hasPrefix("area unsupported: the area needs") == true)
        #expect(model.addDisabledReason?.contains("choose a smaller area or a lower zoom") == true)
        #expect(!model.canAdd)
    }

    @Test func refusedPlanIsShownAndAddStaysDisabled() async throws {
        let client = RecordingCatalogClient(failPlans: true)
        let (model, document) = model(client)
        defer { document.close() }
        model.select("overture.places")
        await model.settle()
        #expect(model.plan == nil)
        #expect(model.planError == "/view_extent: the view is not one lon/lat rectangle")
        #expect(model.addDisabledReason == model.planError)
        #expect(!model.canAdd)
    }

    @Test func changingAreaInvalidatesAddBeforeTheNextMainActorTurn() async throws {
        let client = RecordingCatalogClient(), launcher = RecordingLauncher()
        let (model, document) = model(client, launcher: launcher)
        defer { document.close() }
        model.select("natural-earth.ne_110m_admin_0_countries")
        await model.settle()
        let original = try #require(model.plan?.planId)
        #expect(model.canAdd)

        let bounds = CatalogGeographicBounds(west: -105.5, south: 39.5, east: -105, north: 40)
        model.chooseTypedBounds(bounds)
        #expect(!model.canAdd)
        #expect(model.add() == nil)
        #expect(launcher.planIds.isEmpty)

        await model.settle()
        let updated = try #require(model.plan)
        #expect(updated.area.bounds == bounds)
        #expect(updated.planId != original)
        #expect(model.add() == "job-1")
        #expect(launcher.planIds == [updated.planId])
    }

    /// The single Add call site hands on the plan exactly as the engine sent it.
    @Test func addPassesThePlanBytesToTheLauncher() async throws {
        let client = RecordingCatalogClient(), launcher = RecordingLauncher()
        let (model, document) = model(client, launcher: launcher)
        defer { document.close() }
        model.select("natural-earth.ne_110m_admin_0_countries")
        await model.settle()
        #expect(model.canAdd && model.addDisabledReason == nil)
        #expect(model.add() == "job-1")
        #expect(launcher.planJSONs == [try #require(model.planJSON)])
        #expect(launcher.planIds == [try #require(model.plan?.planId)])
    }

    /// The app's launcher runs the engine's job: Add is enabled for every
    /// unblocked plan and starts it, returning the job id. Served from a
    /// closed loopback port (never a real provider), the job fails with a
    /// transport diagnostic and adds nothing.
    @Test func engineLauncherStartsTheJobAndAFailedJobAddsNothing() async throws {
        let document = MapDocument()
        defer { document.close() }
        try document.engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:1")
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client,
                                       launcher: EngineCatalogAcquisitionLauncher(engine: document.engine))
        let revision = document.engine.revision()
        let layers = document.engine.listLayers().count
        model.select("fixture.places")
        await model.settle()
        #expect(model.canAdd && model.addDisabledReason == nil)
        let jobId = try #require(model.add())
        #expect(model.addError == nil)
        let deadline = Date().addingTimeInterval(5)
        var record = document.engine.jobRecord(jobId: jobId)
        while record.map({ $0.state != .failed && $0.state != .completed && $0.state != .cancelled }) ?? true,
              Date() < deadline {
            try await Task.sleep(for: .milliseconds(20))
            record = document.engine.jobRecord(jobId: jobId)
        }
        #expect(record?.state == .failed)
        #expect(record?.diagnostic?.contains("download failed") == true)
        #expect(document.engine.revision() == revision)
        #expect(document.engine.listLayers().count == layers)
    }

    @Test func gebcoEditionAndSourceTypesRequireReviewedAdd() async throws {
        let client = RecordingCatalogClient()
        let launcher = RecordingLauncher()
        let (model, document) = model(client, launcher: launcher)
        defer { document.close() }
        model.browse(.elevation)
        await model.settle()
        var choice = try #require(CatalogGebco(id: "gebco.2026-surface"))
        model.select(choice.id)
        model.chooseTypedBounds(.init(west: -1.8, south: 50.7, east: -1.2, north: 50.8))
        await model.settle()
        #expect(model.canAdd && model.plan?.destination.canRevealArea == true)
        let remote = try #require(model.plan)
        #expect(!remote.usesBundledSolent)
        #expect(CatalogPlanForm.networkRows(remote).first?.value == remote.destination.destinationHost)
        model.chooseArea(CatalogGebco.solent)
        #expect(!model.canAdd)
        #expect(model.add() == nil)
        await model.settle()
        #expect(model.canAdd && model.plan?.destination.canRevealArea == false)
        let firstID = model.plan?.planId
        choice.subIce = true
        choice.includeTypes = true
        model.select(choice.id)
        await model.settle()
        let plan = try #require(model.plan)
        #expect(plan.datasetId == "gebco.2026-sub-ice-tid")
        #expect(plan.planId != firstID)
        #expect(plan.release.id == "GEBCO_2026")
        #expect(plan.usesBundledSolent)
        #expect(CatalogPlanForm.networkRows(plan).first?.value == "On this Mac · Solent sample")
        #expect(CatalogPlanForm.networkNote(plan).contains("no network requests"))
        var unknown = plan
        unknown.estimates.requests.value = nil
        #expect(!unknown.usesBundledSolent)
        #expect(plan.estimates.requests.value == 0)
        #expect(!plan.destination.canRevealArea)
        #expect(launcher.planIds.isEmpty)
        model.clip = false
        await model.settle()
        #expect(!model.canAdd && model.add() == nil)
        #expect(launcher.planIds.isEmpty)
        model.clip = true
        await model.settle()
        #expect(model.add() == "job-1")
        #expect(launcher.planIds == [plan.planId])
    }

    @Test func collectionsFilterTheEnginePageAndChipsEdit() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.search()
        await model.settle()
        let all = model.visibleHits.map(\.datasetId)
        #expect(all == model.page?.hits.map(\.datasetId))
        #expect(model.overtureProducts.contains { $0.product == "buildings" })
        model.collection = .elevation
        #expect(Set(model.visibleHits.map(\.datasetId)) == [
            "aws.terrain-tiles", "copernicus.glo-30",
            "gebco.2026-sub-ice", "gebco.2026-sub-ice-tid", "gebco.2026-surface", "gebco.2026-surface-tid",
            // #354: USGS 3DEP through The National Map.
            "usgs.3dep-13as", "usgs.3dep-1as", "usgs.3dep-1as-tetons", "usgs.3dep-1m",
        ])
        model.collection = .naturalEarth
        #expect(model.visibleHits.allSatisfy { $0.datasetId.hasPrefix("natural-earth.") } && !model.visibleHits.isEmpty)
        model.collection = .overture(product: "places")
        #expect(model.visibleHits.map(\.datasetId) == ["overture.places"])
        model.collection = .projectFolder
        #expect(model.visibleHits.isEmpty)
        // Chips: data names a collection, category adds search words.
        var chips = model.chips
        #expect(chips.map(\.kind) == [.data, .category, .area, .release])
        #expect(chips.last?.editable == false)
        chips[0].value = "Natural Earth"
        chips[1].value = "countries"
        model.chips = chips
        await model.settle()
        #expect(model.collection == .naturalEarth)
        if case .search(let json) = client.calls.last { #expect(json.contains(#""text":"countries""#)) }
        else { Issue.record("expected a search for the category words") }
        #expect(client.calls.allSatisfy { if case .describe = $0 { false } else { true } })

        // A sidebar collection browses all of it, whatever was searched.
        model.query = "buildings"; model.search()
        await model.settle()
        model.browse(.overture(product: "land_cover"))
        await model.settle()
        #expect(model.query.isEmpty && model.visibleHits.map(\.datasetId) == ["overture.land_cover"])
        #expect(model.selectedDatasetId == "overture.land_cover" && model.plan?.datasetId == "overture.land_cover")
    }
}
