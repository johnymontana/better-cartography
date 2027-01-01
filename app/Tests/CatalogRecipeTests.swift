// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing

/// Records every recipe call and forwards it to a real engine: the card may
/// call only the two offline inspections.
final class RecordingRecipeClient: CatalogRecipeClient {
    private let engine: Engine
    private let recorded = Mutex<[String]>([])
    init(engine: Engine) { self.engine = engine }
    var calls: [String] { recorded.withLock { $0 } }
    func catalogRecipeList(areaJson: String) throws -> String {
        recorded.withLock { $0.append("list") }
        return try engine.catalogRecipeList(areaJson: areaJson)
    }
    func catalogRecipePlan(requestJson: String) throws -> String {
        recorded.withLock { $0.append("plan " + requestJson) }
        return try engine.catalogRecipePlan(requestJson: requestJson)
    }
}

final class RecordingRecipeLauncher: CatalogRecipeLauncher {
    private let runs = Mutex<[(json: String, id: String)]>([])
    var ids: [String] { runs.withLock { $0.map(\.id) } }
    var jsons: [String] { runs.withLock { $0.map(\.json) } }
    func runRecipe(planJson: String, recipePlanId: String) throws -> String {
        runs.withLock { $0.append((planJson, recipePlanId)) }; return "job-1"
    }
}

/// #361: the suggested basemap card from engine replies alone. Deterministic
/// mapping evidence, not on-screen or VoiceOver qualification.
@MainActor @Suite
struct CatalogRecipeTests {
    /// A Tetons-area map (a lon/lat view inside the recipe's coverage).
    private func tetonsDocument() throws -> MapDocument {
        let document = MapDocument()
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        try document.engine.setViewExtent(extent: ViewExtent(minX: -110.85, minY: 43.65, maxX: -110.65, maxY: 43.85))
        return document
    }

    @Test func decodesTheEngineRecipeReplies() throws {
        let document = try tetonsDocument()
        defer { document.close() }
        let listed = try CatalogJSON.decode([CatalogRecipeSummary].self,
                                            from: document.engine.catalogRecipeList(areaJson: #"{"kind":"map_extent"}"#))
        let tetons = try #require(listed.first { $0.recipeId == "tetons" })
        #expect(tetons.fits && tetons.fitsReason == nil)
        #expect(tetons.groupName == "Tetons basemap")
        #expect(tetons.roles.map(\.role) == ["relief", "countries", "transportation", "buildings", "places"])
        let text = try document.engine.catalogRecipePlan(
            requestJson: #"{"recipe_id":"tetons","area":{"kind":"map_extent"}}"#)
        let plan = try CatalogJSON.decode(CatalogRecipePlan.self, from: text)
        #expect(plan.roles.count == 5)
        #expect(!plan.keepCompleted)
        #expect(plan.stages.last == "add_group")
        #expect(plan.roles.allSatisfy { $0.plan?.area == plan.area })
        #expect(plan.totalDownloadBytes.value == nil && plan.totalDownloadBytes.reason != nil)
        // A failed job's result: no group.
        let failed = try CatalogJSON.decode(CatalogRecipeOutcome.self, from: #"""
            {"group_id":null,"group_name":"Tetons basemap","partial":false,
             "roles":[{"role":"relief","status":"failed","layer_id":null,"snapshot":null,
                       "duplicate_ids":[],"code":"size_cap","reason":"too large"}]}
            """#)
        #expect(failed.groupId == nil && failed.roles[0].code == "size_cap")
    }

    @Test func cardListsRolesAndTheToggleIsOffAndReplans() async throws {
        let document = try tetonsDocument()
        defer { document.close() }
        let client = RecordingRecipeClient(engine: document.engine)
        let launcher = RecordingRecipeLauncher()
        let model = CatalogRecipeModel(document: document, client: client, launcher: launcher)
        #expect(!model.keepCompleted, "Keep completed layers is off by default")
        model.refresh(area: .mapExtent)
        await model.settle()
        let suggested = try #require(model.suggested)
        #expect(suggested.recipeId == "tetons")
        let lines = model.roleLines
        #expect(lines.map(\.role) == ["relief", "countries", "transportation", "buildings", "places"])
        #expect(lines[0].dataset == "Copernicus DEM GLO-30")
        #expect(lines[0].download.hasPrefix("unknown: "))
        #expect(lines.allSatisfy { $0.missing == nil })
        #expect(model.totalDownload?.hasPrefix("unknown: ") == true)
        #expect(model.canAdd && model.addDisabledReason == nil)
        let first = try #require(model.plan)
        model.keepCompleted = true
        await model.settle()
        let kept = try #require(model.plan)
        #expect(kept.keepCompleted && kept.recipePlanId != first.recipePlanId)
        #expect(client.calls.filter { $0.hasPrefix("plan ") }.count == 2)
        // Add hands the plan on byte for byte, keyed by its id.
        #expect(model.add() == nil)
        model.review()
        #expect(model.add() == "job-1")
        #expect(launcher.ids == [kept.recipePlanId])
        #expect(try CatalogJSON.decode(CatalogRecipePlan.self, from: launcher.jsons[0]) == kept)
        #expect(document.engine.listLayers().isEmpty, "the card commits nothing itself")
    }

    @Test func outsideTetonsWorldReferenceIsAvailable() async throws {
        let document = MapDocument()
        defer { document.close() }
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        try document.engine.setViewExtent(extent: ViewExtent(minX: 7.52, minY: 46.10, maxX: 7.62, maxY: 46.22))
        let model = CatalogRecipeModel(document: document, client: document.engine, launcher: RecordingRecipeLauncher())
        model.refresh(area: .mapExtent)
        await model.settle()
        #expect(model.suggested?.recipeId == "world-reference")
        #expect(model.recipes.contains { $0.recipeId == "tetons" && !$0.fits })
        model.select("tetons")
        await model.settle()
        #expect(!model.canAdd && model.add() == nil)
    }

    @Test func changedMapRequiresANewGroupReview() async throws {
        let document = try tetonsDocument()
        defer { document.close() }
        let launcher = RecordingRecipeLauncher()
        let model = CatalogRecipeModel(document: document, client: document.engine, launcher: launcher)
        model.refresh(area: .mapExtent)
        await model.settle()
        model.review()
        let first = try #require(model.reviewedID)
        try document.engine.setViewExtent(extent: ViewExtent(minX: -110.83, minY: 43.65, maxX: -110.65, maxY: 43.85))
        #expect(model.add() == nil && launcher.ids.isEmpty)
        #expect(model.reviewedID == nil && model.addError != nil)
        await model.settle()
        let second = try #require(model.plan?.recipePlanId)
        #expect(first != second)
        #expect(model.add() == nil)
        model.review()
        #expect(model.add() == "job-1" && launcher.ids == [second])
    }

    @Test func reusedFirstRoleDoesNotHideOtherDownloadsOrGrantPayerConsent() throws {
        let document = try tetonsDocument()
        defer { document.close() }
        let text = try document.engine.catalogRecipePlan(
            requestJson: #"{"recipe_id":"world-reference","area":{"kind":"map_extent"}}"#)
        var plan = try CatalogJSON.decode(CatalogRecipePlan.self, from: text)
        let first = try #require(plan.roles[0].plan)
        let second = try #require(plan.roles[1].plan)
        plan.roles[0].plan = nil
        plan.roles[0].local = .init(layerId: "saved", planId: first.planId, offline: true)
        #expect(plan.destinations.first == second.destination)
        #expect(!plan.needsSeparateApproval)
        plan.roles[1].plan?.credential = .profile(profileId: "test")
        #expect(plan.needsSeparateApproval)
        plan.roles[1].plan = second
        plan.roles[1].plan?.connectionScope = .init(profileId: "test", providerProfile: "aws",
            destinationHost: second.destination.destinationHost, intendedUse: "download", cost: "aws_requester_pays")
        #expect(plan.needsSeparateApproval)
    }

    @Test func offlineActionsRequireTheCurrentRecipeLayerReceipt() throws {
        let document = MapDocument()
        defer { document.close() }
        var report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: LayerSourceTextTests.reportJSON)
        report.snapshot.credential = .profile(profileId: "reviewed")
        var role = CatalogRecipeRoleOutcome(role: "places", status: "added", layerId: report.layerId,
                                            snapshot: report.snapshot, duplicateIds: [])
        let request = CatalogRecipeOfflineSection.Request(layerID: report.layerId,
                                                          generation: document.state.refreshGeneration)
        let section = try #require(request.section(in: document, role: role, report: report))
        #expect(!section.hasSubset && section.credential == report.snapshot.credential)
        #expect(StudioSourceText.hosts(section.locations) == ["127.0.0.1:8765"])
        #expect(request.section(in: document, role: role, report: nil) == nil)
        var other = report
        other.layerId = "different-layer"
        #expect(request.section(in: document, role: role, report: other) == nil)
        report.snapshot.resolvedAssets[0].location = "https://changed.example.invalid/places"
        #expect(request.section(in: document, role: role, report: report) == nil)
        report.snapshot.overture = .init(options: .init(fields: ["id"], split: false), localSha256: "verified")
        role.snapshot = report.snapshot
        #expect(request.section(in: document, role: role, report: report)?.hasSubset == true)
        document.state.refresh(from: document.engine)
        #expect(request.section(in: document, role: role, report: report) == nil)
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func sharedExamplesMatchAllPresetsAndRequiredRefusal() throws {
        struct Example: Decodable {
            let recipeId: String
            let scale: UInt32
            let roles: [String]
            let required: [String]
            let bytes: UInt64?
            let choices: [String: CatalogRecipeChoice]
            let missing: [String]
        }
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let file = root.appendingPathComponent("testdata/recipe-examples/presets.json")
        let cases = try CatalogJSON.decoder.decode([Example].self, from: Data(contentsOf: file))
        let document = try tetonsDocument()
        defer { document.close() }
        for example in cases {
            let request = CatalogRecipePlanRequest(recipeId: example.recipeId, area: .mapExtent,
                                                   keepCompleted: false, choices: example.choices)
            let text = try document.engine.catalogRecipePlan(requestJson: CatalogJSON.encodeText(request))
            let plan = try CatalogJSON.decode(CatalogRecipePlan.self, from: text)
            #expect(plan.scaleDenominator == example.scale)
            #expect(plan.roles.map(\.role) == example.roles)
            #expect(plan.roles.filter(\.required).map(\.role) == example.required)
            #expect(plan.totalDownloadBytes.value == example.bytes)
            #expect(plan.missingRoles.map(\.role) == example.missing)
            #expect(plan.acquirable == example.missing.isEmpty)
        }
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func sourceOverridesStayWithThePresetAndEditsInvalidateReview() async throws {
        let document = try tetonsDocument()
        defer { document.close() }
        let launcher = RecordingRecipeLauncher()
        let model = CatalogRecipeModel(document: document, client: document.engine, launcher: launcher)
        model.refresh(area: .mapExtent)
        await model.settle()
        model.select("hiking")
        let explicit = CatalogRecipeChoice(kind: "download", datasetId: "overture.transportation")
        model.choose(explicit, for: "paths")
        await model.settle()
        model.review()
        #expect(model.reviewedID != nil)
        model.choose(.init(kind: "omit"), for: "water")
        #expect(model.reviewedID == nil && !model.canAdd)
        await model.settle()
        #expect(model.canAdd && model.choice(for: "paths") == explicit)
        model.select("urban-context")
        #expect(model.choice(for: "water") == nil)
        model.select("hiking")
        await model.settle()
        #expect(model.choice(for: "water")?.kind == "omit")
        #expect(model.choice(for: "paths") == explicit)
        model.choose(.init(kind: "omit"), for: "paths")
        model.keepCompleted = true
        await model.settle()
        #expect(model.plan?.missingRoles.map(\.role) == ["paths"])
        #expect(!model.canAdd && model.add() == nil && launcher.ids.isEmpty)
    }

    @Test func aMissingRoleLineCarriesTheEnginesReason() throws {
        var role = CatalogRecipePlanRole(role: "land", title: "Land", datasetId: "overture.land_cover",
                                         plan: nil, missing: "licence to check")
        let line = CatalogRecipeModel.line(role)
        #expect(line.missing == "licence to check")
        #expect(line.download == "unknown: not in this build")
        role.missing = nil
        #expect(CatalogRecipeModel.line(role).missing == nil)
    }

    @Test func hikingReviewShowsWholeRegionalDownloadAndCoverage() throws {
        let document = try tetonsDocument()
        defer { document.close() }
        try document.engine.setViewExtent(extent: ViewExtent(minX: 9.50, minY: 47.12, maxX: 9.53, maxY: 47.15))
        let request = CatalogRecipePlanRequest(recipeId: "hiking", area: .mapExtent, keepCompleted: false,
            choices: ["paths": .init(kind: "download", datasetId: "osm.liechtenstein-trails")])
        let text = try document.engine.catalogRecipePlan(requestJson: CatalogJSON.encodeText(request))
        let plan = try CatalogJSON.decode(CatalogRecipePlan.self, from: text)
        let paths = try #require(plan.roles.first { $0.role == "paths" })
        let estimate = try #require(paths.plan?.estimates.downloadBytes)
        let bytes = try #require(estimate.value)
        let reason = try #require(estimate.reason)
        let line = CatalogRecipeModel.line(paths)
        #expect(line.download.contains(bytes.formatted()))
        #expect(line.download.contains(reason))
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func activityRestoresPresetAndOverridesButNotDownloadApproval() async throws {
        let document = try tetonsDocument()
        defer { document.close() }
        try document.engine.setViewExtent(extent: ViewExtent(minX: 9.50, minY: 47.12, maxX: 9.53, maxY: 47.15))
        let launcher = RecordingRecipeLauncher()
        let model = CatalogRecipeModel(document: document, client: document.engine, launcher: launcher)
        model.refresh(area: .mapExtent)
        await model.settle()
        model.select("hiking")
        let paths = CatalogRecipeChoice(kind: "download", datasetId: "osm.liechtenstein-trails")
        model.choose(paths, for: "paths")
        model.choose(.init(kind: "omit"), for: "water")
        model.keepCompleted = true
        await model.settle()
        let original = try #require(model.plan)
        model.review()
        model.confirmedOSMPlan = original.recipePlanId
        let job = try #require(model.add())
        guard case .recipe(let request) = document.studioActivity.review(for: job) else {
            Issue.record("Expected recipe inputs for the launched job"); return
        }
        model.choose(nil, for: "paths")
        model.select("urban-context")
        model.keepCompleted = false
        await model.settle()
        model.review()
        model.restore(request)
        #expect(model.planJSON == nil && model.reviewedID == nil)
        await model.settle()
        #expect(model.plan?.recipeId == "hiking" && model.keepCompleted)
        #expect(model.plan?.area.kind == .typedBounds(bounds: original.area.bounds))
        #expect(model.choice(for: "paths") == paths && model.choice(for: "water")?.kind == "omit")
        #expect(model.confirmedOSMPlan == nil && model.downloadsRegionalOSM)
        model.review()
        #expect(!model.canAdd && model.add() == nil)
        #expect(launcher.ids == [original.recipePlanId])
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func regionalDownloadNeedsConfirmationForTheReviewedGroup() async throws {
        let document = try tetonsDocument()
        defer { document.close() }
        try document.engine.setViewExtent(extent: ViewExtent(minX: 9.50, minY: 47.12, maxX: 9.53, maxY: 47.15))
        let launcher = RecordingRecipeLauncher()
        let model = CatalogRecipeModel(document: document, client: document.engine, launcher: launcher)
        model.refresh(area: .mapExtent)
        await model.settle()
        model.select("hiking")
        model.choose(.init(kind: "download", datasetId: "osm.liechtenstein-trails"), for: "paths")
        await model.settle()
        model.customizing = true
        model.review()
        let first = try #require(model.reviewedID)
        #expect(model.downloadsRegionalOSM && !model.canAdd)
        #expect(model.add() == nil && launcher.ids.isEmpty)
        model.confirmedOSMPlan = first
        #expect(model.canAdd)
        model.customizing = false
        #expect(model.confirmedOSMPlan == nil && model.reviewedID == nil)
        #expect(model.add() == nil && launcher.ids.isEmpty)
        model.customizing = true
        model.review()
        model.confirmedOSMPlan = first
        model.choose(.init(kind: "omit"), for: "water")
        #expect(model.confirmedOSMPlan == nil && model.reviewedID == nil)
        await model.settle()
        model.review()
        let second = try #require(model.reviewedID)
        #expect(first != second)
        model.confirmedOSMPlan = first
        #expect(model.add() == nil && launcher.ids.isEmpty)
        model.confirmedOSMPlan = second
        #expect(model.add() == "job-1")
        #expect(launcher.ids == [second] && model.confirmedOSMPlan == nil)
        #expect(document.engine.jobList().isEmpty)
    }

    @Test func deliveryRequiresTheRecordedChildrenInDrawingOrder() throws {
        var group = try CatalogJSON.decode(CatalogRecipeOutcome.self, from: #"""
            {"group_id":"g","group_name":"Hiking","partial":false,
             "roles":[{"role":"relief","status":"added","layer_id":"a","duplicate_ids":[]},
                      {"role":"water","status":"omitted","duplicate_ids":[]},
                      {"role":"paths","status":"added","layer_id":"b","duplicate_ids":[]}]}
            """#)
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: LayerSourceTextTests.reportJSON)
        group.roles[0].snapshot = report.snapshot
        #expect(!group.matchesChildren(["a", "b"]))
        group.roles[2].snapshot = report.snapshot
        #expect(group.matchesChildren(["a", "b"]))
        var gaps = group
        gaps.roles[0].snapshot?.completeness = .partial(missing: "One tile")
        #expect(!gaps.matchesChildren(["a", "b"]))
        gaps.partial = true
        #expect(gaps.matchesChildren(["a", "b"]))
        gaps.roles[0].snapshot?.completeness = .unknown(reason: "No receipt")
        #expect(!gaps.matchesChildren(["a", "b"]))
        #expect(!group.matchesChildren(["a"]))
        #expect(!group.matchesChildren(["b", "a"]))
        #expect(!group.matchesChildren(["a", "b", "c"]))
        var duplicate = group
        duplicate.roles[2].layerId = "a"
        #expect(!duplicate.matchesChildren(["a", "a"]))
        var incomplete = group
        incomplete.roles[1].status = "failed"
        #expect(!incomplete.matchesChildren(["a", "b"]))
        incomplete.partial = true
        #expect(incomplete.matchesChildren(["a", "b"]))
        incomplete.roles[1].status = "not_run"
        #expect(!incomplete.matchesChildren(["a", "b"]))
    }

    @Test func stageTitlesNameTheRoleAndTheGroup() {
        #expect(NetworkJobPresentation.stageTitle("places/download") == "Places · Downloading")
        #expect(NetworkJobPresentation.stageTitle("relief/list_tiles") == "Relief · Listing tiles")
        #expect(NetworkJobPresentation.stageTitle("add_group") == "Adding group to the map")
        #expect(NetworkJobPresentation.stageTitle("download") == "Downloading")
        #expect(NetworkJobPresentation.operationIDs.contains("catalog.recipe.run"))
        let record = JobRecord(id: "job-2", kind: .import, operationId: "catalog.recipe.run", idempotencyKey: nil,
                               label: "Adding Tetons basemap", state: .running, cancelRequested: false,
                               progress: JobProgress(stage: "places/download", done: 512, total: 1024),
                               outputs: [], resultJson: nil, diagnostic: nil, recoveryDirectory: nil)
        let stages = ["places/resolve_release", "places/download", "places/verify", "add_group"]
        let job = NetworkJobPresentation(record: record, stages: stages)
        #expect(job?.currentStageIndex == 1)
        #expect(job?.progress == 0.5)
        #expect(job?.detail.hasPrefix("Places · Downloading · ") == true)
    }
}
