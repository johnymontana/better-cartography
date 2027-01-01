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
    private let sceneReply: String?
    private let pixelReply: (@Sendable (CatalogSceneRead) throws -> String)?
    private let pixels = Mutex<[CatalogSceneRead]>([])
    var pixelRequests: [CatalogSceneRead] { pixels.withLock { $0 } }
    private let planProfile: String?
    init(engine: Engine = Engine(), failPlans: Bool = false, sceneReply: String? = nil,
         planProfile: String? = nil, sceneResponse: String? = nil,
         pixelReply: (@Sendable (CatalogSceneRead) throws -> String)? = nil) {
        self.engine = engine
        self.failPlans = failPlans
        self.sceneReply = sceneReply ?? sceneResponse
        self.pixelReply = pixelReply
        self.planProfile = planProfile
    }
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
        if let planProfile {
            // Plan against a name only. No test credential enters the shared engine store.
            var request = try CatalogJSON.decode(CatalogPlanRequest.self, from: requestJson)
            request.credential = .profile(profileId: planProfile)
            return try engine.catalogPlan(requestJson: CatalogJSON.encodeText(request))
        }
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
        // Return even after cancellation to exercise stale reply rejection.
        if let sceneReply { return sceneReply }
        return try engine.catalogStacSearch(requestJson: requestJson, control: control)
    }
    func catalogSceneRead(requestJson: String, control: ServiceDescribeControl) throws -> String {
        let request = try CatalogJSON.decode(CatalogSceneRead.self, from: requestJson)
        pixels.withLock { $0.append(request) }
        guard let pixelReply else { throw EngineError.Failed(message: "Unexpected pixel read.") }
        return try pixelReply(request)
    }
}

struct NotInThisBuildLauncher: CatalogAcquisitionLauncher {
    static let reason = "Add to Map is not in this build"
    var availability: CatalogAcquisitionAvailability { .notInThisBuild(Self.reason) }
    func run(planJson: String, planId: String) throws -> String { throw EngineError.Failed(message: Self.reason) }
}

final class RecordingLauncher: CatalogAcquisitionLauncher {
    private let runs = Mutex<[(json: String, id: String, payer: String?)]>([])
    var availability: CatalogAcquisitionAvailability { .available }
    var planJSONs: [String] { runs.withLock { $0.map(\.json) } }
    var planIds: [String] { runs.withLock { $0.map(\.id) } }
    var approvedPayers: [String] { runs.withLock { $0.compactMap(\.payer) } }
    func run(planJson: String, planId: String) throws -> String {
        runs.withLock { entries in
            entries.append((planJson, planId, nil))
            return "job-\(entries.count)"
        }
    }
    func runApproved(planJson: String, planId: String, awsPayer: String) throws -> String {
        runs.withLock { $0.append((planJson, planId, awsPayer)) }
        return "paid-job"
    }
}

@MainActor
struct CatalogSearchModelTests {
    @Test func firmsWindowIsBoundToItsPlanAndNeedsAKey() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let report = try CatalogFirmsReport.read(engine, dataset: CatalogFirmsReport.day, layer: nil)
        #expect(report.days == 1 && report.freshness == "not_retrieved")
        #expect(report.warning.contains("safe route"))
        #expect(throws: (any Error).self) { try CatalogFirmsReport.read(engine, dataset: "world", layer: nil) }
        let model = CatalogSearchModel(document: document, client: engine, launcher: NotInThisBuildLauncher())
        model.interpreter = nil
        model.submitQuery("1 m DEM")
        await model.settleInterpretation()
        model.submitQuery("FIRMS")
        await model.settleInterpretation()
        model.chooseArea(.typedBounds(bounds: .init(west: -110.9, south: 43.5, east: -110.5, north: 43.9)))
        await model.settle()
        #expect(!model.showsSuggestedRecipe)
        let today = try #require(model.visibleHits.prefix(2).first { $0.datasetId == CatalogFirmsReport.day })
        let threeDays = try #require(model.visibleHits.prefix(2).first { $0.datasetId == CatalogFirmsReport.threeDays })
        model.select(today.datasetId)
        await model.settle()
        let day = try #require(model.plan)
        #expect(day.datasetId == today.datasetId && !day.acquirable)
        #expect(day.destination.destinationHost == CatalogFirmsReport.host)
        #expect(day.blockers.contains(.credentialMissing(providerProfile: "firms")))
        model.reviewAlternative(threeDays.datasetId)
        await model.settle()
        let other = try #require(model.plan)
        #expect(other.datasetId == threeDays.datasetId && !other.acquirable)
        #expect(other.planId != day.planId && other.estimates.requests.value == 1)
        #expect(engine.jobList().isEmpty)

        model.browse(.suggested)
        await model.settle()
        #expect(model.showsSuggestedRecipe)
        model.chooseFilters(CatalogSearchFilters(provider: "firms"))
        await model.settle()
        #expect(!model.showsSuggestedRecipe)
        #expect(Set(model.visibleHits.map(\.datasetId)) == [today.datasetId, threeDays.datasetId])
        model.reviewSavedSource(today.datasetId)
        await model.settle()
        model.reviewAlternative(threeDays.datasetId)
        #expect(!model.canAdd && model.plan == nil)
        await model.settle()
        #expect(model.visibleHits.map(\.datasetId) == [threeDays.datasetId])
        #expect(model.plan?.datasetId == threeDays.datasetId && model.add() == nil)
    }

    @Test func firmsUrlsStayOutOfSourceReviewSearchAndChat() async {
        let client = RecordingCatalogClient()
        let (catalog, document) = model(client)
        defer { document.close() }
        let key = String(repeating: "a", count: 32)
        let base = "https://firms.modaps.eosdis.nasa.gov/api/area/"
        let path = base + "csv/" + key + "/VIIRS_NOAA20_NRT/10,40,11,41/1"
        #expect(!CatalogFirmsReport.containsKeyPath(base))
        #expect(CatalogFirmsReport.containsKeyPath("MAP_KEY=" + key))
        #expect(CatalogFirmsReport.containsKeyPath(path.replacingOccurrences(of: "/", with: "%252F")))
        #expect(AgentComposerPresentation.sourceCandidate("Add source " + path) == "")
        let chat = document.chatModel
        let previous = chat.rows
        chat.composer = "Inspect " + path
        let presentation = AgentComposerPresentation()
        presentation.onAddSource = { _ in Issue.record("Unexpected private source handoff"); return false }
        #expect(presentation.submitCatalogRoute(chat))
        #expect(chat.containsPrivateFeedKey && !chat.canSend && !chat.canSubmitComposer)
        chat.submitComposer()
        #expect(chat.rows == previous && !chat.busy)
        chat.composer = "Find FIRMS"
        #expect(!chat.containsPrivateFeedKey)
        catalog.interpreter = nil
        catalog.submitQuery(path)
        await catalog.settleInterpretation()
        #expect(catalog.query == "FIRMS")
        #expect(!client.calls.contains { if case .search(let json) = $0 { json.contains(key) } else { false } })
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func firmsClockChecksBothBoundariesWithoutPolling() {
        func next(_ at: Int64) -> Int64? {
            CatalogFirmsReport(datasetId: CatalogFirmsReport.day, days: 1, checkedAt: at,
                               freshness: "clock_uncertain", observationStart: 50, observationEnd: 60,
                               retrievedAt: 100, expiresAt: 10_900, count: 2, warning: "", request: "", citation: "").nextCheck
        }
        #expect(next(99) == 100)
        #expect(next(100) == 10_900)
        #expect(next(10_900) == nil)
    }

    private func model(_ client: RecordingCatalogClient, launcher: any CatalogAcquisitionLauncher = NotInThisBuildLauncher())
        -> (CatalogSearchModel, MapDocument) {
        let document = MapDocument()
        return (CatalogSearchModel(document: document, client: client, launcher: launcher), document)
    }

    @Test func closingAddSourceCancelsTheTicketAndForgetsTheDraftWithoutWaitingForTheView() {
        let (catalog, document) = model(RecordingCatalogClient())
        defer { document.close() }
        let revision = document.engine.revision()
        let ticket = ServiceDescribeControl()
        catalog.sourceCandidate = "https://example.org/ogc"
        catalog.addingSource = true
        let draft = catalog.sourceReview
        draft.url = catalog.sourceCandidate
        draft.query = "stations"
        draft.selected = ["stations-31"]
        draft.control = ticket
        catalog.addingSource = false
        #expect(ticket.isCancelled())
        #expect(draft.control == nil)
        #expect(draft.url.isEmpty && draft.query.isEmpty && draft.selected.isEmpty)
        #expect(catalog.sourceCandidate.isEmpty)
        #expect(document.engine.revision() == revision)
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

    @Test func seamlessSelectionStaysOfflineAndNeverInheritsProjectReadiness() async {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        let before = document.engine.revision()
        model.select(CatalogSeamlessTile.dataset)
        await model.settle()
        #expect(model.descriptor?.id == CatalogSeamlessTile.dataset)
        #expect(model.addDisabledReason?.contains("Show source footprints") == true)
        #expect(model.surveySearch == nil && !model.canAdd)
        #expect(client.calls.count == 2)
        model.select(CatalogSurveyChoice.dataset)
        await model.settle()
        #expect(model.addDisabledReason?.contains("Find surveys") == true)
        #expect(model.surveySearch == nil && !model.canAdd)
        #expect(client.calls.count == 4)
        #expect(document.engine.revision() == before)
    }

    @Test func seamlessCellUsesSignedAlbersMetresAndExclusiveUpperEdges() throws {
        typealias Tile = CatalogSeamlessTile
        let tile = try CatalogJSON.decode(Tile.self, from: #"""
        {"grid":{"west":-10000,"north":450000},"window":[-2,445000,0,445002],
         "production_date":"2026-08-21","tile_version":1,"spec":0,
         "listed_bytes":447032905,"verified_bytes":447032917,
         "footprint_sha256":"0000000000000000000000000000000000000000000000000000000000000000",
         "footprints":[{"kind":"backfill","resolution_m":10.0,"rectangles":[[-2,445000,-1,445002]]}]}
        """#)
        #expect(tile.valid)
        #expect(tile.name == "n0450w0010")
        let cell = try #require(tile.example(of: .backfill))
        #expect(cell.centre == "-1.5 E · 445000.5 N")
        #expect(tile.footprint(at: cell)?.resolutionM == 10)
        #expect(tile.footprint(at: .init(x: -1, y: 445000)) == nil)
        #expect(tile.footprint(at: .init(x: -2, y: 445002)) == nil)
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

    @Test func hydroProductsCompareBeforeExplicitAddAndRefuseTheWrongRegion() async throws {
        let launcher = RecordingLauncher()
        let document = MapDocument()
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(), launcher: launcher, pageSize: 1)
        defer { document.close() }
        let bounds = CatalogGeographicBounds(west: -110.85, south: 43.65, east: -110.70, north: 43.8)
        model.chooseArea(.typedBounds(bounds: bounds))
        model.browse(.hydrosheds)
        await model.settle()
        #expect(model.visibleHits.isEmpty && !model.canAdd)
        model.chooseHydro(.na, level: "06")
        await model.settle()
        #expect(model.visibleHits.map(\.datasetId) == ["hydrosheds.rivers-na", "hydrosheds.basins-na-06", "hydrosheds.lakes"])
        #expect(model.canAdd)
        let river = try #require(model.plan)
        model.browse(.projectFolder)
        #expect(!model.canAdd)
        model.leaveProjectFolder()
        #expect(model.collection == .hydrosheds && model.hydroRegion == .na)
        #expect(model.plan == river && model.canAdd)
        #expect(model.page?.total == 3 && !model.canLoadNextPage)
        model.select("hydrosheds.basins-na-06")
        model.chooseHydro(.na, level: "12")
        #expect(!model.canAdd && model.add() == nil)
        await model.settle()
        #expect(model.plan?.datasetId == "hydrosheds.basins-na-12")
        let comparison = CatalogCompareModel(document: document, client: document.engine)
        model.compareHydro(using: comparison)
        await comparison.settle()
        #expect(comparison.comparison?.entries.map(\.datasetId) == model.hydroIDs)
        #expect(comparison.comparison?.entries.last?.licenceName == "CC BY 4.0")
        #expect(launcher.planIds.isEmpty)
        #expect(model.add() == "job-1")
        let reviewed = try #require(model.plan?.planId)
        #expect(launcher.planIds == [reviewed])
        model.chooseFilters(.init(availability: "blocked"))
        #expect(!model.canAdd && model.add() == nil)
        await model.settle()
        #expect(model.visibleHits.isEmpty && !model.canCompareHydro && !model.canAdd)
        model.chooseFilters(.init())
        await model.settle()
        model.chooseHydro(.gr, level: "12")
        await model.settle()
        #expect(model.plan?.datasetId == "hydrosheds.basins-gr-12")
        #expect(!model.canAdd)
        #expect(model.add() == nil)
        #expect(launcher.planIds.count == 1)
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
    @Test func activityReopensOriginalDatasetWithoutSendingAnotherRequest() async throws {
        let client = RecordingCatalogClient(), launcher = RecordingLauncher()
        let (model, document) = model(client, launcher: launcher)
        defer { document.close() }
        let dataset = "natural-earth.ne_110m_admin_0_countries"
        model.select(dataset)
        await model.settle()
        model.layerName = "Original countries"
        await model.settle()
        let id = try #require(model.add())
        model.select("fixture.places")
        await model.settle()
        guard case .dataset(let inputs) = document.studioActivity.review(for: id) else {
            Issue.record("Expected reviewed acquisition inputs"); return
        }
        model.review(inputs)
        #expect(model.planJSON == nil)
        await model.settle()
        #expect(model.selectedDatasetId == dataset && model.layerName == "Original countries")
        #expect(model.plan?.datasetId == dataset)
        #expect(launcher.planIds.count == 1)
    }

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

    @Test func gebcoNumericExportNeedsBothEditionAndCurrentTerms() {
        func evidence(_ edition: String?) -> GebcoEvidence {
            GebcoEvidence(matched: false, edition: edition, variant: nil, cells: 0,
                          missingElevations: 0, sourceTypes: [], interpretation: "", warning: "")
        }
        let grid = evidence("GEBCO_2026")
        #expect(grid.canExportNumericGrid(redistribution: .conditional))
        #expect(grid.canExportNumericGrid(redistribution: .allowed))
        #expect(!grid.canExportNumericGrid(redistribution: .blocked))
        #expect(!grid.canExportNumericGrid(redistribution: .unknown))
        #expect(!grid.canExportNumericGrid(redistribution: nil))
        #expect(!evidence(nil).canExportNumericGrid(redistribution: .conditional))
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

    @Test func projectFolderSuspendsProviderActionsWithoutClearingInputs() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.query = "buildings"
        model.search()
        await model.settle()
        model.select("overture.buildings")
        await model.settle()
        let id = try #require(model.plan?.planId)
        let calls = client.calls.count
        model.browse(.projectFolder)
        #expect(!model.canAdd && model.add() == nil)
        model.leaveProjectFolder()
        #expect(model.query == "buildings" && model.collection == .suggested)
        #expect(model.plan?.planId == id && client.calls.count == calls)
    }

    @Test func pagingAppendsMatchingRowsAndKeepsSelection() async throws {
        let client = RecordingCatalogClient()
        let document = MapDocument()
        defer { document.close() }
        let model = CatalogSearchModel(document: document, client: client,
                                       launcher: NotInThisBuildLauncher(), pageSize: 2)
        model.browse(.naturalEarth)
        await model.settle()
        let first = try #require(model.selectedDatasetId)
        #expect(model.visibleHits.count == 2 && model.page?.nextCursor != nil)
        let total = try #require(model.page?.total)
        for _ in 0..<Int(total) where model.page?.nextCursor != nil {
            model.nextPage()
            model.nextPage()
            await model.settle()
        }
        #expect(model.page?.nextCursor == nil && model.searchError == nil)
        #expect(model.visibleHits.allSatisfy { $0.datasetId.hasPrefix("natural-earth.") })
        #expect(Set(model.visibleHits.map(\.datasetId)).count == Int(total))
        #expect(model.visibleHits.count == Int(total))
        #expect(model.selectedDatasetId == first && model.plan?.datasetId == first)
        model.chooseCollection(.suggested)
        await model.settle()
        model.nextPage()
        model.chooseCollection(.elevation)
        await model.settle()
        #expect(model.visibleHits.count == 2)
        #expect(model.visibleHits.allSatisfy(CatalogCollection.elevation.contains))
        #expect(model.page?.offset == 0)
    }

    @Test func osmRequiresFullRegionConfirmationAndKeepsLocalPathsPrivate() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: engine),
                                       launcher: EngineCatalogAcquisitionLauncher(engine: engine))
        let revision = engine.revision()
        model.browse(.openStreetMap)
        await model.settle()
        #expect(model.visibleHits.count == 3)
        model.select("osm.liechtenstein-trails")
        model.chooseArea(.typedBounds(bounds: .init(west: 9.5, south: 47.1, east: 9.6, north: 47.2)))
        await model.settle()
        let plan = try #require(model.plan)
        #expect(plan.estimates.downloadBytes.value == 3_255_783)
        #expect(CatalogPlanForm.areaRuleRow(plan) != nil)
        #expect(CatalogPlanForm.result(plan, isRaster: false).contains("editable working copy"))
        #expect(!model.canAdd)
        model.confirmedOSMPlan = plan.planId
        #expect(model.canAdd)
        let previousArea = model.areaKind
        model.chooseArea(.typedBounds(bounds: .init(west: 9.5, south: 47.1, east: 9.55, north: 47.15)))
        #expect(!model.canAdd && model.confirmedOSMPlan == nil)
        await model.settle()
        #expect(model.plan?.planId != plan.planId && !model.canAdd)
        model.chooseArea(previousArea)
        await model.settle()
        #expect(model.plan?.planId == plan.planId && !model.canAdd)
        let report = try await CatalogOSMReview.read(engine: engine,
            request: .init(region: "liechtenstein", budgetBytes: 1024))
        #expect(report.blocker != nil && report.wholeFileBytes == 3_255_783)
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("testdata/osm/border-v1.osm.pbf").path
        #expect(throws: (any Error).self) {
            try engine.catalogOsmFiles(paths: [path], preset: "trails", confirmOdbl: false)
        }
        let text = try engine.catalogOsmFiles(paths: [path], preset: "trails", confirmOdbl: true)
        #expect(!text.contains("border-v1"))
        model.select("osm-local.trails")
        await model.settle()
        #expect(model.plan?.estimates.downloadBytes.value == 0)
        #expect(model.canAdd && model.confirmedOSMPlan == nil)
        #expect(engine.revision() == revision)
    }

    @Test func pagingNeverAppendsAcrossDocumentRevisions() async throws {
        let document = MapDocument()
        defer { document.close() }
        let client = RecordingCatalogClient(engine: document.engine)
        let model = CatalogSearchModel(document: document, client: client,
                                       launcher: NotInThisBuildLauncher(), pageSize: 2)
        model.chooseCollection(.naturalEarth)
        await model.settle()
        let first = try #require(model.page)
        #expect(model.canLoadNextPage)
        model.nextPage()
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        document.changed()
        await model.settle()
        #expect(model.page == first)
        #expect(!model.canLoadNextPage && model.searchError == nil)
    }

    @Test func explicitCollectionSurvivesAnInterpretedQuery() async {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.chooseCollection(.services)
        model.submitQuery("1 m DEM")
        await model.settleInterpretation()
        #expect(model.collection == .services && model.visibleHits.isEmpty)
        model.removeChip(.data)
        await model.settle()
        #expect(model.visibleHits.first?.datasetId == "usgs.3dep-1m")
        #expect(model.visibleHits.first?.listing == "supported")
    }

    @Test func waterReviewFollowsOnlyTheChosenSource() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                       launcher: launcher)
        model.chooseArea(.typedBounds(bounds: .init(west: -105.18, south: 40.05, east: -105.17, north: 40.06)))
        model.reviewSavedSource(CatalogWater.watersheds)
        await model.settle()
        #expect(model.plan?.areaRule == .clip)
        let selection = CatalogWaterSelection(stationIds: ["USGS-00000001"], parameterCode: "00060",
                                              start: "2024-05-01", end: "2024-05-03")
        // From a pinned context source, the model must load a new search page.
        model.chooseWater(selection)
        await model.settle()
        #expect(model.plan?.datasetId == CatalogWater.observations)
        #expect(model.plan?.serviceOptions?.water == selection)
        #expect(!model.canAdd)

        // A newer explicit choice wins over the default station selection.
        // Reopening observations cannot reuse dates or IDs from an earlier review.
        model.browse(.water)
        #expect(model.plan == nil && !model.canAdd)
        model.select(CatalogWater.observations)
        await model.settle()
        let reopened = try #require(model.plan)
        #expect(reopened.datasetId == CatalogWater.observations)
        #expect(reopened.serviceOptions?.water == nil)
        #expect(!model.canAdd && model.add() == nil)
        #expect(launcher.planIds.isEmpty)
    }

    @Test func worldCoverSearchRespectsTheChosenCollectionAndArea() async {
        let (catalog, document) = model(RecordingCatalogClient())
        defer { document.close() }
        catalog.interpreter = nil
        let area = CatalogAreaKind.place(name: "Matterhorn", provider: "manual",
            bounds: .init(west: 7.65793, south: 45.97658, east: 7.65804, north: 45.97666))
        catalog.browse(.elevation)
        await catalog.settle()
        catalog.chooseArea(area)
        await catalog.settle()
        catalog.submitQuery("WorldCover")
        await catalog.settleInterpretation()
        #expect(catalog.collection == .elevation)
        #expect(catalog.searchError == nil && catalog.visibleHits.isEmpty)

        catalog.browse(.landCover)
        await catalog.settle()
        catalog.submitQuery("WorldCover")
        await catalog.settleInterpretation()
        #expect(catalog.collection == .landCover)
        #expect(catalog.areaKind == area)
        #expect(catalog.searchError == nil)
        #expect(Set(catalog.visibleHits.map(\.datasetId)) == [
            "worldcover.map-2020-v100", "worldcover.map-2021-v200",
        ])
    }

    @Test func worldCoverEditionSwitchReplacesAPinnedResultAndItsCredit() async throws {
        let document = MapDocument()
        defer { document.close() }
        let launcher = RecordingLauncher()
        let catalog = CatalogSearchModel(document: document, client: RecordingCatalogClient(engine: document.engine),
                                         launcher: launcher)
        let revision = document.engine.revision()
        let older = "worldcover.map-2020-v100", newer = "worldcover.map-2021-v200"
        catalog.chooseArea(CatalogSwissSurvey.matterhorn)
        catalog.reviewSavedSource(older)
        await catalog.settle()
        let first = try #require(catalog.plan)
        #expect(first.datasetId == older && first.attribution?.contains("2020") == true)
        catalog.reviewAlternative(newer)
        #expect(!catalog.canAdd && catalog.add() == nil)
        await catalog.settle()
        let next = try #require(catalog.plan)
        #expect(catalog.visibleHits.map(\.datasetId) == [newer])
        #expect(next.datasetId == newer && next.planId != first.planId)
        #expect(next.attribution?.contains("2021") == true && next.area == first.area)
        #expect(next.transfer?.unit == "cog_window" && next.transfer?.checkpointBudget?.approvedChargeCents == 0)
        #expect(launcher.planIds.isEmpty && document.engine.revision() == revision)
    }

    @Test func dataChipSelectsBothWorldCoverEditions() async {
        let (catalog, document) = model(RecordingCatalogClient())
        defer { document.close() }
        catalog.apply(.init(kind: .data, value: " land cover ", editable: true))
        await catalog.settle()
        #expect(catalog.collection == .landCover)
        #expect(Set(catalog.visibleHits.map(\.datasetId)) == [
            "worldcover.map-2020-v100", "worldcover.map-2021-v200",
        ])
    }

    @Test func landCoverChangesNeedEditionReviewButNamesOpenSearch() {
        #expect(CatalogComposerRoute.query(from: "Find forest change across these years") == nil)
        #expect(CatalogComposerRoute.query(from: "Find WorldCover") == "WorldCover")
        #expect(CatalogComposerRoute.query(from: "Find “forest change”") == "“forest change”")
    }

    @Test func collectionsFilterBeforePagingAndChipsEdit() async throws {
        let client = RecordingCatalogClient()
        let (model, document) = model(client)
        defer { document.close() }
        model.search()
        await model.settle()
        let all = model.visibleHits.map(\.datasetId)
        #expect(all == model.page?.hits.map(\.datasetId))
        #expect(model.overtureProducts.contains { $0.product == "buildings" })
        model.chooseCollection(.elevation)
        await model.settle()
        #expect(Set(model.visibleHits.map(\.datasetId)) == [
            "aws.terrain-tiles", "copernicus.glo-30", "copernicus.glo-90",
            "gebco.2026-sub-ice", "gebco.2026-sub-ice-tid", "gebco.2026-surface", "gebco.2026-surface-tid",
            "opentopography.usgs-1m",
            "swisstopo.swissalti3d",
            // #354: USGS 3DEP through The National Map.
            "usgs.3dep-13as", "usgs.3dep-1as", "usgs.3dep-1as-tetons", "usgs.3dep-1m", "usgs.3dep-s1m",
        ])
        model.chooseCollection(.naturalEarth)
        await model.settle()
        #expect(model.visibleHits.allSatisfy { $0.datasetId.hasPrefix("natural-earth.") } && !model.visibleHits.isEmpty)
        model.chooseCollection(.overture(product: "places"))
        await model.settle()
        #expect(model.visibleHits.map(\.datasetId) == ["overture.places"])
        model.chooseCollection(.projectFolder)
        await model.settle()
        #expect(model.visibleHits.isEmpty)
        // Chips: data names a collection, category adds search words.
        var chips = model.chips
        #expect(chips.map(\.kind) == [.data, .category, .area, .release])
        #expect(chips.last?.editable == false)
        chips[0].value = "Natural Earth"
        chips[1].value = "countries"
        let before = client.calls.count
        model.chips = chips
        await model.settle()
        #expect(model.collection == .naturalEarth)
        let searches = client.calls.dropFirst(before)
        #expect(searches.count == 1)
        if case .search(let json) = searches.last {
            let request = try CatalogJSON.decode(CatalogSearchRequest.self, from: json)
            #expect(request.text == "countries")
            #expect(request.filters == CatalogSearchFilters(role: "natural_earth"))
        } else { Issue.record("expected a search for the category words") }
        #expect(model.page?.text == "countries")
        #expect(model.visibleHits.contains { $0.datasetId == "natural-earth.ne_110m_admin_0_countries" })
        #expect(model.visibleHits.allSatisfy(CatalogCollection.naturalEarth.contains))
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
