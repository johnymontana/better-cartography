// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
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
/// recipes for the map area and the plan of the selected preset. Every
/// source decision is replanned by the engine. Add goes to `launcher`.
@MainActor @Observable
final class CatalogRecipeModel {
    let document: MapDocument
    let inventory = StudioProductInventory()
    var reviewing = false { didSet { if oldValue && !reviewing { edit() } } }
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

    var awaitingRecipe: Bool {
        guard let started else { return false }
        return switch document.catalogJobs.terminalStates[started.job] {
        case .cancelled, .failed: false
        case .completed: started.plan.recipePlanId == plan?.recipePlanId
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

    /// Keep explicit source choices separate for each preset for as long
    /// as this Catalog workspace stays open, including area changes.
    private(set) var selectedID: String?
    private var choices: [String: [String: CatalogRecipeChoice]] = [:]
    var customizing = false { didSet { if oldValue && !customizing { edit() } } }
    private(set) var reviewedID: String?
    var confirmedOSMPlan: String?

    /// An explicit regional PBF choice downloads the whole file even when
    /// the map covers only a small part of the region.
    var downloadsRegionalOSM: Bool {
        plan?.roles.contains { $0.missing == nil && $0.plan?.providerId == "osm" } == true
    }
    private(set) var started: (job: String, plan: CatalogRecipePlan)?

    var suggested: CatalogRecipeSummary? {
        recipes.first { $0.recipeId == selectedID } ?? recipes.first(where: \.fits)
    }

    func select(_ id: String) {
        guard recipes.contains(where: { $0.recipeId == id }) else { return }
        selectedID = id
        replan()
    }

    func choice(for role: String) -> CatalogRecipeChoice? {
        guard let recipe = suggested else { return nil }
        return choices[recipe.recipeId]?[role]
    }

    func choose(_ choice: CatalogRecipeChoice?, for role: String) {
        guard let recipe = suggested else { return }
        choices[recipe.recipeId, default: [:]][role] = choice
        replan()
    }

    func review() {
        guard !isPlanning, let plan else { return }
        reviewedID = plan.recipePlanId
    }

    func edit() {
        reviewedID = nil
        confirmedOSMPlan = nil
    }

    /// A refreshed preview can differ from the job the user actually
    /// approved. Keep progress and errors tied to its frozen stage list.
    var activePlan: CatalogRecipePlan? {
        guard let started, started.job == document.catalogJobs.live?.id,
              started.plan.recipeId == suggested?.recipeId else { return nil }
        return started.plan
    }

    var jobFailure: String? {
        guard let started, let job = document.catalogJobs.last, started.job == job.id,
              started.plan.recipeId == suggested?.recipeId else { return nil }
        switch job.state {
        case .failed, .cancelled, .unknownEffect:
            return job.diagnostic ?? "No group confirmed. Check the job before retrying."
        default: return nil
        }
    }

    var delivered: CatalogRecipeOutcome? {
        guard let job = document.catalogJobs.last, job.operationId == NetworkJobPresentation.recipeOperationID,
              job.state == .completed, let json = job.resultJson,
              let outcome = try? CatalogJSON.decode(CatalogRecipeOutcome.self, from: json),
              outcome.recipeId == suggested?.recipeId, let group = outcome.groupId,
              let reviewed = outcome.recipePlanId, job.idempotencyKey?.split(separator: "#").first.map(String.init) == reviewed,
              document.state.layers.contains(where: { $0.id == group && $0.kind == "group" }) else { return nil }
        if let started {
            guard job.id == started.job, outcome.matchesReview(started.plan) else { return nil }
        }
        // The job records what was added. A later move, deletion or reorder
        // can leave the group itself intact while changing its contents.
        let children = document.state.layers.filter { $0.parentId == group }.map(\.id)
        guard outcome.matchesChildren(children) else { return nil }
        return outcome
    }

    /// A refreshed preview can have a different plan ID. Use the job the user
    /// started, or the validated delivery receipt after reopening Catalog.
    var assistantCheck: CatalogRecipeCheck? {
        if let started {
            guard started.plan.recipeId == suggested?.recipeId,
                  document.catalogJobs.terminalStates[started.job] != nil else { return nil }
            return CatalogRecipeCheck(recipeID: started.plan.recipeId, planID: started.plan.recipePlanId, jobID: started.job)
        }
        guard let outcome = delivered, let recipe = outcome.recipeId, let plan = outcome.recipePlanId,
              let job = document.catalogJobs.last else { return nil }
        return CatalogRecipeCheck(recipeID: recipe, planID: plan, jobID: job.id)
    }

    /// The engine decides whether all included roles can run.
    var canAdd: Bool {
        guard !document.isLocked, !awaitingRecipe, !inventory.loading, existingLayer == nil, let plan, planJSON != nil,
              !isPlanning, error == nil else { return false }
        if downloadsRegionalOSM, confirmedOSMPlan != plan.recipePlanId { return false }
        return plan.acquirable && !plan.needsSeparateApproval && document.catalogJobs.live == nil
    }

    /// List the recipes for `area` and plan the one that fits (offline).
    func refresh(area: CatalogAreaKind) {
        self.area = area
        replan()
    }

    /// Activity stores only the inputs. Recheck local layers and prices and
    /// require a fresh group review, including any full-file confirmation.
    func restore(_ request: CatalogRecipePlanRequest) {
        selectedID = request.recipeId
        choices[request.recipeId] = request.choices
        area = request.area
        if keepCompleted == request.keepCompleted { replan() }
        else { keepCompleted = request.keepCompleted }
    }

    private func replan() {
        edit()
        plan = nil
        planJSON = nil
        addError = nil
        error = nil
        let selected = selectedID
        let choices = self.choices
        sequence &+= 1
        let sequence = sequence
        let area = area
        let keep = keepCompleted
        let engine = document.engine
        let client = client
        isPlanning = true
        inFlight = Task { @MainActor [weak self] in
            guard self?.sequence == sequence else { return }
            let reply: Result<([CatalogRecipeSummary], (String, CatalogRecipePlan)?), Error>
            do {
                let areaJSON = try CatalogJSON.encodeText(area)
                let listed = try await Task.detached { try client.catalogRecipeList(areaJson: areaJSON) }.value
                guard self?.sequence == sequence else { return }
                let recipes = try CatalogJSON.decode([CatalogRecipeSummary].self, from: listed)
                if let fit = recipes.first(where: { $0.recipeId == selected }) ?? recipes.first(where: \.fits) {
                    let request = try CatalogJSON.encodeText(
                        CatalogRecipePlanRequest(recipeId: fit.recipeId, area: area, keepCompleted: keep,
                                                 choices: choices[fit.recipeId] ?? [:]))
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
        guard canAdd, let planJSON, let plan, reviewedID == plan.recipePlanId else { return nil }
        guard plan.area.frozenAtRevision == document.engine.revision() else {
            replan()
            addError = "The map changed. Review the updated sources before adding the group."
            return nil
        }
        do {
            addError = nil
            let job = try launcher.runRecipe(planJson: planJSON, recipePlanId: plan.recipePlanId)
            document.catalogJobs.rememberRecipeLaunch(job, plan: plan)
            let request = CatalogRecipePlanRequest(recipeId: plan.recipeId, area: plan.area.reviewArea,
                                                   keepCompleted: plan.keepCompleted, choices: choices[plan.recipeId] ?? [:])
            document.studioActivity.remember(.recipe(request), for: job)
            started = (job, plan)
            edit()
            return job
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
        if let local = role.local {
            download = local.offline ? "Saved · Offline · No download" : "Check local files"
        } else if role.choice?.kind == "omit" {
            download = role.required ? "Required source missing" : "Omitted"
        } else if let estimate = role.plan?.estimates.downloadBytes {
            if let bytes = estimate.value, role.plan?.providerId == "osm" {
                let size = "\(bytes.formatted()) bytes"
                download = estimate.reason.map { "\(size) · \($0)" } ?? size
            } else {
                download = estimate.value.map { "≈ " + CatalogText.bytes($0) }
                    ?? "unknown: \(estimate.reason ?? "not estimated")"
            }
        } else {
            download = "unknown: not in this build"
        }
        return RoleLine(role: role.role, title: role.title, dataset: role.plan?.title ?? role.datasetId,
                        licence: role.plan.map { CatalogText.licence($0.licence) } ?? role.local?.licence ?? "—",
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
        guard let plan else { return nil }
        if plan.needsSeparateApproval { return "Review and authorize connected or paid sources individually." }
        guard !plan.acquirable else { return nil }
        if !plan.fits { return "The map area is outside this basemap's coverage." }
        if plan.roles.contains(where: { $0.required && $0.missing != nil }) {
            return "Restore the required source or choose a compatible alternative."
        }
        if !plan.missingRoles.isEmpty && !plan.keepCompleted {
            return "Some layers cannot be added for this area. Turn on Keep completed layers to add the rest."
        }
        return "No layer of this basemap can be added for this area."
    }
}
