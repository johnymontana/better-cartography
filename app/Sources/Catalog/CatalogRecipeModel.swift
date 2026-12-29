// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The two offline recipe inspections (#361), as JSON text. Separate from
/// `CatalogEngineClient`, so its test doubles are untouched.
protocol CatalogRecipeClient: Sendable {
    func catalogRecipeList(areaJson: String) throws -> String
    func catalogRecipePlan(requestJson: String) throws -> String
}

/// The single place that may start a recipe job: the plan JSON exactly as
/// `catalog_recipe_plan` returned it, keyed by its `recipe_plan_id`, so a
/// second click replays the job and Add after Cancel or a failure starts a
/// new one (`Session::recipe_retry_request`). The reply is the job id.
protocol CatalogRecipeLauncher: Sendable {
    func runRecipe(planJson: String, recipePlanId: String) throws -> String
}

extension Engine: CatalogRecipeClient {}

extension Engine: CatalogRecipeLauncher {
    func runRecipe(planJson: String, recipePlanId: String) throws -> String {
        try catalogRecipeRun(planJson: planJson, idempotencyKey: recipePlanId)
    }
}

/// "Suggested for This Map"'s basemap card (#361, board 04): the bundled
/// recipes for the map area and the plan of the first one that fits. Every
/// value comes from the engine's offline inspections; the model adds no
/// recipe logic. Add goes to `launcher`, the single call site.
@MainActor @Observable
final class CatalogRecipeModel {
    let document: MapDocument
    let inventory = StudioProductInventory()
    var reviewing = false
    @ObservationIgnored private let client: any CatalogRecipeClient
    @ObservationIgnored private let launcher: any CatalogRecipeLauncher

    private(set) var sources: [String: CatalogDatasetDescriptor] = [:]
    private(set) var recipes: [CatalogRecipeSummary] = []
    /// The plan of `suggested`, as decoded.
    private(set) var plan: CatalogRecipePlan?
    /// The plan exactly as the engine returned it: what Add hands on.
    private(set) var planJSON: String?
    private(set) var error: String?
    private(set) var addError: String?
    private(set) var isPlanning = false
    private(set) var launched: (plan: String, job: String)?

    var awaitingRecipe: Bool {
        guard let launched else { return false }
        return switch document.catalogJobs.terminalStates[launched.job] {
        case .cancelled, .failed: false
        case .completed: launched.plan == plan?.recipePlanId
        default: true
        }
    }

    /// Match an actual previously delivered plan only. Approximate
    /// matches are informative, never a substitute for an engine plan.
    private var existingLayer: String? {
        guard let plan else { return nil }
        for role in plan.roles where role.missing == nil {
            guard let request = role.plan, request.acquirable else { continue }
            if let record = inventory.matching(role.datasetId).first(where: {
                $0.snapshot.completeness == .complete && $0.snapshot.planId == request.planId
            }) { return record.layerName }
        }
        return nil
    }

    /// Publish the roles that complete when another fails or is missing.
    /// Off by default; changing it plans again (it is part of the plan id).
    var keepCompleted = false { didSet { if keepCompleted != oldValue { replan() } } }

    @ObservationIgnored private var area: CatalogAreaKind = .mapExtent
    @ObservationIgnored private var sequence: UInt64 = 0
    @ObservationIgnored private var inFlight: Task<Void, Never>?

    init(document: MapDocument, client: any CatalogRecipeClient, launcher: any CatalogRecipeLauncher) {
        self.document = document; self.client = client; self.launcher = launcher
    }

    /// The recipe the card shows: the first that fits the area.
    var suggested: CatalogRecipeSummary? { recipes.first(where: \.fits) }

    /// Add Basemap is enabled when the engine says the plan can run.
    var canAdd: Bool {
        guard !document.isLocked, !awaitingRecipe, !inventory.loading, existingLayer == nil, let plan, planJSON != nil,
              !isPlanning, error == nil else { return false }
        return plan.acquirable
    }

    /// List the recipes for `area` and plan the one that fits (offline).
    func refresh(area: CatalogAreaKind) {
        self.area = area
        replan(listing: true)
    }

    private func replan(listing: Bool = false) {
        sequence &+= 1
        let sequence = sequence
        let area = area
        let keep = keepCompleted
        let engine = document.engine
        let client = client
        isPlanning = true
        planJSON = nil
        addError = nil
        inFlight = Task { @MainActor [weak self] in
            let reply: Result<([CatalogRecipeSummary], (String, CatalogRecipePlan)?), Error>
            do {
                let areaJSON = try CatalogJSON.encodeText(area)
                let listed = try await Task.detached { try client.catalogRecipeList(areaJson: areaJSON) }.value
                let recipes = try CatalogJSON.decode([CatalogRecipeSummary].self, from: listed)
                if let fit = recipes.first(where: \.fits) {
                    let request = try CatalogJSON.encodeText(
                        CatalogRecipePlanRequest(recipeId: fit.recipeId, area: area, keepCompleted: keep))
                    let text = try await Task.detached { try client.catalogRecipePlan(requestJson: request) }.value
                    reply = .success((recipes, (text, try CatalogJSON.decode(CatalogRecipePlan.self, from: text))))
                } else {
                    reply = .success((recipes, nil))
                }
            } catch { reply = .failure(error) }
            var descriptors: [String: CatalogDatasetDescriptor] = [:]
            if case .success((_, let planned?)) = reply {
                let roles = planned.1.roles
                descriptors = await Task.detached {
                    var result: [String: CatalogDatasetDescriptor] = [:]
                    for role in roles {
                        guard let json = try? engine.catalogDescribe(datasetId: role.datasetId),
                              let source = try? CatalogJSON.decode(CatalogDatasetDescriptor.self, from: json),
                              source.id == role.datasetId, source.release == role.plan?.release else { continue }
                        result[role.datasetId] = source
                    }
                    return result
                }.value
            }
            guard let self, sequence == self.sequence else { return }
            self.sources = descriptors
            self.isPlanning = false
            switch reply {
            case .success(let (recipes, planned)):
                self.recipes = recipes; self.error = nil
                self.planJSON = planned?.0; self.plan = planned?.1
            case .failure(let error):
                self.plan = nil; self.planJSON = nil
                self.error = CatalogText.message(error)
            }
        }
    }

    /// Add Basemap: the reviewed plan, byte for byte, to the launcher.
    @discardableResult
    func add() -> String? {
        guard canAdd, let planJSON, let plan else { return nil }
        do {
            addError = nil
            let id = try launcher.runRecipe(planJson: planJSON, recipePlanId: plan.recipePlanId)
            launched = (plan.recipePlanId, id)
            document.studioActivity.remember(.recipe(plan.area.reviewArea, plan.keepCompleted), for: id)
            return id
        }
        catch { addError = CatalogText.message(error); return nil }
    }

    /// Wait until the inspection in flight has applied its reply.
    func settle() async { await inFlight?.value }

    // MARK: Presentation (the engine's values, worded)

    /// One line per role: "Relief · Copernicus DEM GLO-30".
    struct RoleLine: Equatable, Identifiable, Sendable {
        let role: String
        let title: String
        let dataset: String
        let licence: String
        /// "≈ 1.2 MB", or "unknown: <reason>".
        let download: String
        let missing: String?
        var id: String { role }
    }

    var roleLines: [RoleLine] {
        guard let plan else { return [] }
        return plan.roles.map(Self.line)
    }

    static func line(_ role: CatalogRecipePlanRole) -> RoleLine {
        let download: String
        if let estimate = role.plan?.estimates.downloadBytes {
            download = estimate.value.map { "≈ " + CatalogText.bytes($0) }
                ?? "unknown: \(estimate.reason ?? "not estimated")"
        } else {
            download = "unknown: not in this build"
        }
        return RoleLine(role: role.role, title: role.title, dataset: role.plan?.title ?? role.datasetId,
                        licence: role.plan.map { CatalogText.licence($0.licence) } ?? "—",
                        download: download, missing: role.missing)
    }

    /// The recipe's total download: known only when every role's is.
    var totalDownload: String? {
        guard let total = plan?.totalDownloadBytes else { return nil }
        return total.value.map { "≈ " + CatalogText.bytes($0) } ?? "unknown: \(total.reason ?? "not estimated")"
    }

    /// Why Add Basemap is disabled; `nil` when enabled or nothing is planned.
    var addDisabledReason: String? {
        if document.isLocked { return "Unlock this map to add a basemap." }
        if awaitingRecipe { return "Already submitted. Check Activity for the result." }
        if let error { return error }
        if let existingLayer {
            return "“\(existingLayer)” already covers this request. Add the remaining sources individually."
        }
        guard let plan, !plan.acquirable else { return nil }
        if !plan.fits { return "The map area is outside this basemap's coverage." }
        if !plan.missingRoles.isEmpty && !plan.keepCompleted {
            return "Some layers cannot be added for this area. Turn on Keep completed layers to add the rest."
        }
        return "No layer of this basemap can be added for this area."
    }
}
