// Better Cartography — proprietary, see app/LICENSE.
import Dispatch
import Foundation
import Synchronization

/// A host-only restriction on one ordinary run. This grants no permissions.
/// Approval still happens via the original keyed request and engine policy.
public enum WorkflowRunStep: Sendable, Equatable {
    case design(revision: UInt64, replay: ProposalReplay? = nil)
    case png(revision: UInt64, path: String)

    func admits(_ operation: String, arguments: String, revision: UInt64) -> Bool {
        switch self {
        case .design(let expected, let replay):
            guard expected == revision, operation == "agent.proposal.begin" else { return false }
            return replay?.matches(arguments, revision: revision) ?? true
        case .png(let expected, let path):
            guard expected == revision, operation == "export.raster.run",
                  let args = try? JSONValue.parse(arguments), let file = args["path"]?.stringValue,
                  file.utf8.elementsEqual(path.utf8) else { return false }
            return args["format"] == .string("png")
                && args["world_file"]?.boolValue != true && args["terrain_layer"] == nil
                && args["extent"] == nil && (args["extent_mode"] ?? .string("current_view")) == .string("current_view")
        }
    }
}

/// The per-run state every tool call of the bridge shares (#502, #564): the revision the
/// agent last saw, the next idempotency key and the run's engine queue. #329 creates one
/// per agent run and calls `ToolBridge.beginTurn()` before each turn.
///
/// - Every tool call, manifest or control, takes the next key, `OperationKey(runID:index:)`
///   with a 1-based index, so a key's index is the call's ordinal in the run (#324) and
///   the engine sees it as `idempotency_key` on every `invoke` (#535).
/// - Every engine call of the run (action, job, inspect, discovery) runs inside an action
///   slot: on the run's serial GCD queue, one at a time. GCD threads are not Swift's
///   cooperative pool, so a blocking engine call never occupies a cooperative thread, and
///   read → invoke → observe of one call cannot interleave with another call's (#564).
/// - `action` and `job` rows are sent with `expectedRevision` read inside the slot;
///   `inspect` rows with none. `lastKnownRevision` follows every `success` and
///   `unchanged` outcome, never a `stale_revision`, and never moves backwards: after a
///   stale call the agent must read again (an inspection reports the current revision)
///   before it can act.
public final class TurnContext: Sendable {
    public let runID: UUID
    private let state: Mutex<State>
    private let queue: DispatchQueue

    struct State {
        var lastKnownRevision: UInt64
        var proposalRequired = false
        var adviceOnly = false
        var constraintOnly = false
        var textFrameOnly = false
        var paintOnly = false
        var pageSetupRequired = false
        var workflowStep: WorkflowRunStep?
        var issuedWorkflowAction = false
        var labelOverlapRequired = false
        var catalogRightsIDs: [String]?
        var catalogLookouts = false
        var catalogHealth = false
        var catalogCover = false
        var firmsGoal: (text: String, intent: PhaseRouter.FirmsIntent)?
        var catalogRefresh = false
        var aerialGoal: String?
        var catalogScenes = false
        var landsatGoal: String?
        var catalogTransfer = false
        var catalogACS = false
        var regionalGoal: String?
        var catalogSingleInspection: String?
        var usfsTrails = false
        var catalogDirectory = false
        var catalogDownloadableLayer = false
        var catalogCensus = false
        var censusGoal: String?
        var swissGoal: String?
        var openTopographyGoal: String?
        var waterGoal: String?
        var waterNeedsArea = false
        var editableGoal: String?
        var osmGoal: String?
        var districtOutlinesGoal: String?
        var naturalEarthGoal: String?
        var administrativeGoal: String?
        var catalogGebco = false
        var catalogLibrary = false
        var catalogPlaces = false
        var catalogRecipe: String?
        var catalogSurvey = false
        var catalogTerrain = false
        var catalogBareEarth = false
        var catalogPlanRequired = false
        var catalogNamedArea = false
        var catalogMapConfirmed = false
        var index = 0
        var calls: [(key: String, operationID: String)] = []
    }

    /// Only host request routing may tighten this latch. Phase-switch text and
    /// discovery never loosen it for an already admitted run.
    func requireProposal(for request: RoutingRequest, ranking: PhaseRanking) {
        if state.withLock({ $0.catalogPlanRequired || $0.pageSetupRequired || $0.catalogRightsIDs != nil }) { return }
        if ranking.collaborationRoute(for: request) == .proposal {
            state.withLock {
                $0.proposalRequired = true
                if PhaseRouter.isLabelOverlapRequest(request) { $0.labelOverlapRequired = true }
            }
        }
    }
    /// #362: a data request proposes catalog plans; it is not a map design
    /// proposal, and it never adds data. Only the trusted host goal sets this
    /// latch (`requireRoute(forGoal:ranking:)`); model-authored `switch_phase`
    /// text goes through `requireProposal` alone and cannot set it.
    var catalogDownloadableLayer: Bool { state.withLock { $0.catalogDownloadableLayer } }
    var catalogSingleInspection: String? { state.withLock { $0.catalogSingleInspection } }
    var catalogArcGIS: Bool { catalogSingleInspection == "catalog.arcgis.get" }
    var catalogDirectory: Bool { state.withLock { $0.catalogDirectory } }
    var catalogPlaces: Bool { state.withLock { $0.catalogPlaces } }
    var catalogNaturalEarth: Bool { state.withLock { $0.naturalEarthGoal != nil } }
    var catalogLibrary: Bool { state.withLock { $0.catalogLibrary } }
    var catalogLookouts: Bool { state.withLock { $0.catalogLookouts } }
    var catalogGebco: Bool { state.withLock { $0.catalogGebco } }
    var catalogHealth: Bool { state.withLock { $0.catalogHealth } }
    var catalogOSM: Bool { state.withLock { $0.osmGoal != nil } }
    var catalogCover: Bool { state.withLock { $0.catalogCover } }
    var catalogFirms: PhaseRouter.FirmsIntent? { state.withLock { $0.firmsGoal?.intent } }
    var catalogRefresh: Bool { state.withLock { $0.catalogRefresh } }
    var catalogAerial: Bool { state.withLock { $0.aerialGoal != nil } }
    var catalogScenes: Bool { state.withLock { $0.catalogScenes } }
    var catalogACS: Bool { state.withLock { $0.catalogACS } }
    var catalogCensus: Bool { state.withLock { $0.catalogCensus } }
    var catalogTerrain: Bool { state.withLock { $0.catalogTerrain } }
    var catalogTransfer: Bool { state.withLock { $0.catalogTransfer } }
    var catalogRecipe: String? { state.withLock { $0.catalogRecipe } }
    var catalogSurvey: Bool { state.withLock { $0.catalogSurvey } }

    func requireCatalogPlan(forGoal request: RoutingRequest, ranking: PhaseRanking) {
        guard PhaseRouter.isCatalogDataRequest(request), ranking.catalog.manifest.row(id: "catalog.proposal.get") != nil else { return }
        let lower = PhaseRouter.catalogRequestText(request)
        let words = lower.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        let naturalEarth = lower.contains("natural earth") || words.contains("world") || words.contains("global")
            || lower.range(of: #"\b(10|50|110)m\b"#, options: .regularExpression) != nil
        let administrative = PhaseRouter.asksForAdministrativeBoundaries(words)
        let district = PhaseRouter.asksForDistrictOutlines(words)
        let editable = words.contains("editable")
        let osm = PhaseRouter.asksForOSM(words)
        let openTopography = PhaseRouter.namesOpenTopography(words)
        let swiss = PhaseRouter.asksForSwissSurvey(words)
        let asksForHealth = words.contains { ["availability", "available", "retired", "health", "registry"].contains($0) }
        let asksForLookouts = words.contains { ["gnis", "lookout", "lookouts"].contains($0) }
        state.withLock {
            if !$0.proposalRequired {
                $0.catalogPlanRequired = true
                if $0.catalogRecipe == nil { $0.catalogRecipe = PhaseRouter.requestedRecipe(words) }
                if administrative, $0.administrativeGoal == nil { $0.administrativeGoal = request.text }
                if openTopography, $0.openTopographyGoal == nil { $0.openTopographyGoal = request.text }
                if swiss, $0.swissGoal == nil { $0.swissGoal = request.text }
                if osm, $0.osmGoal == nil { $0.osmGoal = request.text }
                if words.contains("streamflow"), $0.waterGoal == nil {
                    $0.waterGoal = request.text
                    $0.waterNeedsArea = words.contains("watershed")
                }
                if editable, $0.editableGoal == nil { $0.editableGoal = request.text }
                if district, $0.districtOutlinesGoal == nil { $0.districtOutlinesGoal = request.text }
                if naturalEarth, $0.naturalEarthGoal == nil { $0.naturalEarthGoal = request.text }
                $0.catalogNamedArea = $0.catalogNamedArea || PhaseRouter.needsCatalogAreaReview(request)
                $0.catalogPlaces = $0.catalogPlaces || PhaseRouter.asksForPlaces(request)
                $0.catalogLookouts = $0.catalogLookouts || asksForLookouts
                $0.catalogGebco = $0.catalogGebco || PhaseRouter.asksForGebcoEvidence(words)
                $0.catalogHealth = $0.catalogHealth || asksForHealth
                $0.catalogCover = $0.catalogCover || PhaseRouter.asksForLandCover(words)
                if let intent = PhaseRouter.firmsIntent(words), $0.firmsGoal == nil {
                    $0.firmsGoal = (request.text, intent)
                }
                $0.catalogRefresh = $0.catalogRefresh || PhaseRouter.asksForSourceRefresh(words)
                if PhaseRouter.asksForAerial(words), $0.aerialGoal == nil { $0.aerialGoal = request.text }
                if PhaseRouter.asksForScenes(words) {
                    $0.catalogScenes = true
                    if words.contains("landsat"), !words.contains("sentinel"), $0.landsatGoal == nil {
                        $0.landsatGoal = request.text
                    }
                }
                $0.catalogACS = $0.catalogACS || PhaseRouter.asksForACS(words)
                $0.catalogCensus = $0.catalogCensus || PhaseRouter.asksForCensus(words)
                if ($0.catalogACS || $0.catalogCensus) && $0.censusGoal == nil {
                    $0.censusGoal = request.text
                }
                // Keep explicit providers and editable data on the original
                // proposal, including unsupported Swiss survey spacings.
                let allowTerrainAlternatives = !editable && !osm && !openTopography && !swiss && !administrative && $0.aerialGoal == nil
                $0.catalogTerrain = $0.catalogTerrain || (allowTerrainAlternatives && PhaseRouter.asksForTerrain(words))
                $0.catalogBareEarth = $0.catalogBareEarth || PhaseRouter.asksForBareEarth(words)
                if $0.catalogSingleInspection == nil {
                    if PhaseRouter.asksForArcGIS(words) {
                        $0.catalogSingleInspection = "catalog.arcgis.get"
                        $0.usfsTrails = words.contains("usfs") && words.contains("trails")
                    } else if PhaseRouter.asksForRegion(words) {
                        $0.catalogSingleInspection = "catalog.region.get"
                        $0.regionalGoal = request.text
                    } else if PhaseRouter.asksForOutdoors(words) {
                        $0.catalogSingleInspection = "catalog.outdoors.get"
                    }
                }
                $0.catalogTransfer = $0.catalogTransfer || PhaseRouter.asksForTransfer(words)
                // A generic public lookup would displace host.selection.get
                // for district outlines and selected watershed polygons.
                $0.catalogDirectory = $0.catalogDirectory || (!district &&
                    ((words.contains("public") && !osm && !$0.waterNeedsArea) || words.contains("records") || words.contains("dcat")))
                $0.catalogDownloadableLayer = $0.catalogDownloadableLayer || PhaseRouter.asksForDownloadableLayer(words)
                $0.catalogLibrary = $0.catalogLibrary || PhaseRouter.asksForLibrary(words)
                $0.catalogSurvey = $0.catalogSurvey || (allowTerrainAlternatives && PhaseRouter.asksForSurvey(words))
            }
        }
    }
    /// The trusted host goal's routes: the catalog route first, then the
    /// map-proposal route, which the catalog latch excludes.
    func requireRoute(forGoal request: RoutingRequest, ranking: PhaseRanking) {
        if requiresCatalogRights { return }
        if let ids = PhaseRouter.catalogRightsInspections(request), !requiresCatalogPlan, !requiresProposal {
            state.withLock { $0.catalogRightsIDs = ids }
            return
        }
        let style = StyleRequest(request.text)
        if style.constraintOnly { state.withLock { $0.constraintOnly = true } }
        if style.textFrameOnly { state.withLock { $0.textFrameOnly = true } }
        state.withLock {
            $0.adviceOnly = $0.adviceOnly || style.adviceOnly
            $0.paintOnly = $0.paintOnly || (style.emphasis && style.preserveLabels)
        }
        // Only a complete, bounded human setup can select this route. It
        // cannot relax an existing proposal or catalog restriction.
        if PageComposition.request(request.text) != nil {
            state.withLock {
                if !$0.proposalRequired && !$0.catalogPlanRequired { $0.pageSetupRequired = true }
            }
        }
        requireCatalogPlan(forGoal: request, ranking: ranking)
        requireProposal(for: request, ranking: ranking)
    }
    var requiresCatalogRights: Bool { state.withLock { $0.catalogRightsIDs != nil } }

    /// nil selects ordinary routing. An unavailable inspection in a restricted
    /// host scope never expands this route to proposal or action tools.
    func catalogRightsTools(_ ranking: PhaseRanking) -> [ManifestTool]? {
        guard let ids = state.withLock({ $0.catalogRightsIDs }) else { return nil }
        return ids.compactMap { id in
            guard let tool = ranking.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.isImplemented, tool.row.kind == "inspect" else { return nil }
            return tool
        }
    }

    var requiresAdviceOnly: Bool { state.withLock { $0.adviceOnly } }
    var requiresPageSetup: Bool { state.withLock { $0.pageSetupRequired } }
    var requiresLabelOverlap: Bool { state.withLock { $0.labelOverlapRequired } }
    var requiresProposal: Bool { state.withLock { $0.proposalRequired } }
    var requiresCatalogPlan: Bool { state.withLock { $0.catalogPlanRequired } }
    /// Only an answer from the human question UI can bind an ambiguous
    /// named-place goal to this map. Provider text cannot call this.
    func acceptCatalogAreaAnswer(_ text: String) {
        let answer = text.lowercased().trimmingCharacters(in: .whitespacesAndNewlines.union(.punctuationCharacters))
        state.withLock {
            guard $0.catalogNamedArea || $0.waterNeedsArea else { return }
            $0.catalogMapConfirmed = ["map extent", "use map extent", "use the map extent"].contains(answer)
        }
    }

    func requireWorkflowStep(_ step: WorkflowRunStep) {
        state.withLock {
            $0.workflowStep = step
            if case .design = step { $0.proposalRequired = true }
        }
    }

    func reviewArguments(for operation: String, json: String) -> String {
        guard operation == "agent.proposal.begin",
              case .design(_, .some) = state.withLock({ $0.workflowStep }) else { return json }
        return ProposalReplay.canonicalArguments(json)
    }

    func collaborationRefusal(row: CapabilityRow, argumentsJSON: String,
                              pageEdit: PageComposition.Edit? = nil) -> Outcome? {
        if let ids = state.withLock({ $0.catalogRightsIDs }), !ids.contains(row.id) || row.kind != "inspect" || !row.isImplemented {
            return .denied(reasonCode: "catalog.rights_only", scope: row.id,
                diagnostic: "Inspect the selected layer’s saved source. Only the user can change connections or record licence terms in Catalog.")
        }
        if requiresCatalogRights, row.id == "catalog.source.describe",
           (try? JSONValue.parse(argumentsJSON))?["selected_rights_only"]?.boolValue != true {
            return .denied(reasonCode: "catalog.selection_required", scope: row.id,
                diagnostic: "Use the single current layer_id from host.selection.get with selected_rights_only set to true.")
        }
        if requiresPageSetup && row.kind != "inspect" {
            guard let pageEdit, pageEdit.operation == row.id,
                  ["page.tree.add", "art.frame.add"].contains(row.id),
                  pageEdit.revision == lastKnownRevision,
                  pageEdit.arguments == (try? JSONValue.parse(argumentsJSON)) else {
                return .denied(reasonCode: "page.setup_review_required", scope: row.id)
            }
        }
        if state.withLock({ $0.textFrameOnly }), row.kind != "inspect", row.id != "art.text.set_frame" {
            return .denied(reasonCode: "style.text_frame_only", scope: row.id,
                diagnostic: "Only resize the text frame. Preserve the wording and font.")
        }
        if state.withLock({ $0.constraintOnly }), row.kind != "inspect", row.id != "agent.constraint.add" {
            return .denied(reasonCode: "style.constraint_only", scope: row.id,
                diagnostic: "Only the requested constraint can be submitted for approval. Leave the map unchanged.")
        }
        if requiresAdviceOnly, row.kind != "inspect" {
            return .denied(reasonCode: "style.advice_only", scope: row.id,
                diagnostic: "The user asked for advice. Inspect the current map and explain the choices without staging or editing.")
        }
        if state.withLock({ $0.paintOnly }), row.kind != "inspect",
           row.id != "agent.proposal.begin" || !StyleRequest.onlyFeaturePaint(argumentsJSON) {
            return .denied(reasonCode: "style.preserve_labels", scope: row.id,
                diagnostic: "Propose only the requested feature paint with style.simple.set. Leave labels and manual overrides intact.")
        }
        if requiresCatalogPlan, row.kind != "inspect" || !PhaseRanking.catalogInspectionIDs(lookouts: catalogLookouts, health: catalogHealth, library: catalogLibrary, transfer: catalogTransfer, survey: catalogSurvey, terrain: catalogTerrain, gebco: catalogGebco, naturalEarth: catalogNaturalEarth, census: catalogCensus, acs: catalogACS, places: catalogPlaces, directory: catalogDirectory, downloadableLayer: catalogDownloadableLayer, scenes: catalogScenes, refresh: catalogRefresh, cover: catalogCover, osm: catalogOSM, only: catalogSingleInspection, aerial: catalogAerial, firms: catalogFirms, recipe: catalogRecipe != nil).contains(row.id) {
            // #362: the assistant proposes; Add stays the user's network job in the
            // catalog. A generic dispatcher is still a non-inspection.
            let diagnostic: String
            if catalogFirms != nil {
                diagnostic = "Inspect FIRMS offline. Report observation, retrieval and expiry separately. Thermal points cannot establish route safety. Only the user can review a new Add."
            } else if catalogRefresh {
                diagnostic = "Inspect the selected layer's saved source and current staged diff with catalog.refresh_review.get. Only the user can start Preview Refresh, resolve conflicts and apply changes."
            } else if catalogRecipe != nil {
                diagnostic = "Review saved layers, gaps, credits and download estimates with catalog.recipe.get. Only the user can change sources or start Add."
            } else if catalogSingleInspection == "catalog.region.get" {
                diagnostic = "Inspect the regional record offline with catalog.region.get. Preserve the file, service and metadata distinctions. The user reviews the distribution and starts Add."
            } else if catalogSingleInspection == "catalog.outdoors.get" {
                diagnostic = "Use catalog.outdoors.get for access evidence. Trail presence and land management do not prove access. Only the user can inspect a service or start Add."
            } else if catalogArcGIS {
                diagnostic = "Inspect verified feature access with catalog.arcgis.get only. The user chooses Inspect Layer and starts Add."
            } else if catalogGebco {
                diagnostic = "Read the selected layer with catalog.gebco.describe only. No new data or export is needed."
            } else if catalogDownloadableLayer {
                diagnostic = "Check the selected layer against the local source list and cached distributions only. The user reviews any destination in Catalog."
            } else if catalogAerial {
                diagnostic = "Review the requested NAIP survey offline. Only the user can approve AWS charges and start Add."
            } else if catalogScenes {
                diagnostic = "Use catalog.scene.get for cached evidence only. Ask the user to review the area and dates in Find Scenes, then approve any missing mask or preview."
            } else if catalogPlaces {
                diagnostic = "Locate offline only with catalog.place.query. Ask which candidate before the user chooses an area or label."
            } else if catalogCover {
                diagnostic = "Compare the editions and classes offline with catalog.legend.get. The user chooses any local file, verifies print terms and starts Add."
            } else {
                diagnostic = "This request can only inspect the catalog. The user adds data in Catalog."
            }
            return .denied(reasonCode: "catalog.plan_only", scope: row.id, diagnostic: diagnostic)
        }
        if row.id == "catalog.region.get", let goal = state.withLock({ $0.regionalGoal }),
           (try? JSONValue.parse(argumentsJSON))?["terms"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.region_goal", scope: row.id,
                diagnostic: "Use the original request verbatim to preserve its language, location and edition.")
        }
        if row.id == "catalog.recipe.get", let preset = catalogRecipe {
            let args = try? JSONValue.parse(argumentsJSON)
            guard args?["recipe_id"]?.stringValue == preset, args?["choices"] == nil, args?["keep_completed"] == nil else {
                return .denied(reasonCode: "catalog.preserve_request", scope: row.id,
                    diagnostic: "Inspect the requested preset. Leave source changes and Add to the user in Catalog.")
            }
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.firmsGoal?.text }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.firms_goal", scope: row.id,
                diagnostic: "Keep the original request for thermal detections and its time window.")
        }
        if row.id == "catalog.firms.describe", catalogFirms == .savedLayer,
           (try? JSONValue.parse(argumentsJSON))?["layer_id"]?.stringValue?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false {
            return .denied(reasonCode: "catalog.firms_layer", scope: row.id,
                diagnostic: "Use the saved layer_id from the local source list to check its retrieval and expiry.")
        }
        // An unrelated verified trail layer cannot establish access to USFS trails.
        if row.id == "catalog.arcgis.get", state.withLock({ $0.usfsTrails }) {
            let terms = (try? JSONValue.parse(argumentsJSON))?["terms"]?.stringValue ?? ""
            let words = Set(terms.lowercased().split(whereSeparator: { $0.isWhitespace }).map(String.init))
            if !words.isSuperset(of: ["usfs", "trails"]) {
                return .denied(reasonCode: "catalog.arcgis_goal", scope: row.id,
                    diagnostic: "Check USFS trails. Keep both the publisher and the requested layer in the terms.")
            }
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.aerialGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.aerial_goal", scope: row.id,
                diagnostic: "Keep the original aerial imagery request, survey year and band requirements.")
        }
        // The cached aerial inspection takes a dataset ID, not the human
        // request. Keep it on the requested year and analytic band roles.
        if row.id == "catalog.aerial.get", let goal = state.withLock({ $0.aerialGoal }) {
            let request = PhaseRouter.catalogRequestText(.init(text: goal))
            let words = request.split { !$0.isLetter && !$0.isNumber }
            let years = words.filter { $0.count == 4 && ($0.hasPrefix("19") || $0.hasPrefix("20")) && $0.allSatisfy(\.isNumber) }
            let args = try? JSONValue.parse(argumentsJSON)
            let id = args?["dataset_id"]?.stringValue ?? ""
            let nir = words.contains("nir") || words.contains("rgbir") || request.contains("near infrared") || request.contains("near-infrared")
            if request.contains("naip plus") || request.contains("naip+")
                || (!years.isEmpty && !years.contains(where: { id.contains("-\($0)-") }))
                || (nir && args?["rendered"]?.boolValue == true) {
                return .denied(reasonCode: "catalog.aerial_evidence", scope: row.id,
                    diagnostic: "Use the requested USDA NAIP year and analytic bands. Report missing coverage or unsupported NAIP Plus without substituting another product.")
            }
        }
        // Omitting landsat reads the independent Sentinel cache. Never
        // substitute that evidence for an explicit Landsat request.
        if row.id == "catalog.scene.get", state.withLock({ $0.landsatGoal != nil }),
           (try? JSONValue.parse(argumentsJSON))?["landsat"]?.boolValue != true {
            return .denied(reasonCode: "catalog.landsat_evidence", scope: row.id,
                diagnostic: "Set landsat to true to inspect the reviewed Landsat scenes, host and payer requirements.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.landsatGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.landsat_goal", scope: row.id,
                diagnostic: "Keep the original Landsat request. The user reviews the scene, dates and payer before Add.")
        }
        if row.id == "catalog.directory.query", catalogDownloadableLayer {
            guard let query = (try? JSONValue.parse(argumentsJSON))?["query"],
                  query["bounds"]?.isNull != false,
                  let portals = query["portals"]?.arrayValue, !portals.isEmpty,
                  portals.allSatisfy({ $0 == .string("ogc_records") || $0 == .string("dcat") }) else {
                return .denied(reasonCode: "catalog.layer_directory", scope: row.id,
                    diagnostic: "Use title words with cached ogc_records or dcat distributions. Omit map bounds.")
            }
        }
        // Cached region evidence is safe to read. For a named place,
        // only a confirmed proposal can establish the area for coverage.
        if row.id == "catalog.osm.get", state.withLock({ $0.catalogNamedArea }),
           (try? JSONValue.parse(argumentsJSON))?["request"]?["area"]?.isNull == false {
            return .denied(reasonCode: "catalog.confirm_area", scope: row.id,
                diagnostic: "Omit the area when inspecting cached regions. Use the confirmed map extent in the proposal.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.openTopographyGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.opentopography_goal", scope: row.id,
                diagnostic: "Keep the original OpenTopography request. A direct provider requires a separate user choice.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.swissGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.swiss_goal", scope: row.id,
                diagnostic: "Pass the original survey request verbatim so its year and spacing can be checked.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.censusGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.census_goal", scope: row.id,
                diagnostic: "Pass the original Census request verbatim so its geography, year and scale can be checked.")
        }
        // An inspection cannot silently reword a requested scale or
        // boundary viewpoint before opening a proposal for review.
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.administrativeGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.preserve_request", scope: row.id,
                           diagnostic: "Keep the original boundary source, viewpoint and publication request.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.naturalEarthGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.preserve_request", scope: row.id,
                           diagnostic: "Propose the original Natural Earth request verbatim. Keep its scale and viewpoint.")
        }
        if row.id == "catalog.terrain.get", state.withLock({ $0.catalogBareEarth }) {
            struct Request: Decodable { let bare_earth: Bool }
            guard (try? JSONDecoder().decode(Request.self, from: Data(argumentsJSON.utf8)))?.bare_earth == true else {
                return .denied(reasonCode: "catalog.plan_only", scope: row.id,
                    diagnostic: "The user requested ground heights. Set bare_earth to true. Do not substitute a surface model.")
            }
        }
        // “In this district” requires a selected polygon even if the user
        // confirms the map extent for a separate named-area comparison.
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.districtOutlinesGoal }) {
            let args = try? JSONValue.parse(argumentsJSON)
            guard args?["text"]?.stringValue == goal, args?["area"]?.stringValue == "selected_polygon" else {
                return .denied(reasonCode: "catalog.district_required", scope: row.id,
                    diagnostic: "Keep the original request and use the selected district polygon. Ask for one if missing.")
            }
        } else if requiresCatalogPlan, ["catalog.proposal.get", "catalog.comparison.get", "catalog.elevation_products.query", "catalog.terrain.get", "catalog.recipe.get"].contains(row.id),
                  state.withLock({ $0.catalogNamedArea }) {
            let args = try? JSONValue.parse(argumentsJSON)
            let usesMap = row.id == "catalog.terrain.get"
                ? args?.objectValue != nil && args?["bounds"] == nil
                : args?["area"]?.stringValue == "map_extent"
            guard state.withLock({ $0.catalogMapConfirmed }), usesMap else {
                return .denied(reasonCode: "catalog.confirm_area", scope: row.id,
                    diagnostic: "Ask whether the map extent covers the named place. Use ask_user and wait for “Use map extent”, or have the user choose Area in Catalog. Never guess bounds.")
            }
        }
        if ["catalog.proposal.get", "catalog.comparison.get"].contains(row.id),
           let goal = state.withLock({ $0.waterGoal }) {
            let args = try? JSONValue.parse(argumentsJSON)
            if row.id == "catalog.proposal.get", args?["text"]?.stringValue != goal {
                return .denied(reasonCode: "catalog.water_goal", scope: row.id,
                    diagnostic: "Use the original streamflow request verbatim to preserve the measurement and date range.")
            }
            let area = args?["area"]?.stringValue
            if state.withLock({ $0.waterNeedsArea }), area != "selected_polygon",
               !(area == "map_extent" && state.withLock({ $0.catalogMapConfirmed })) {
                return .denied(reasonCode: "catalog.confirm_area", scope: row.id,
                    diagnostic: "Use the selected watershed polygon from host_selection_get or ask whether to use the map extent. Never invent bounds.")
            }
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.editableGoal }) {
            guard (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue == goal else {
                return .denied(reasonCode: "catalog.editable_features", scope: row.id,
                    diagnostic: "Use the user's request verbatim so a display image cannot replace editable features.")
            }
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.osmGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal {
            return .denied(reasonCode: "catalog.osm_goal", scope: row.id,
                diagnostic: "Keep the original OpenStreetMap source, preset and budget in the proposal.")
        }
        if row.kind != "inspect", let step = state.withLock({ $0.workflowStep }) {
            guard step.admits(row.id, arguments: argumentsJSON, revision: lastKnownRevision),
                  state.withLock({ state in
                      if state.issuedWorkflowAction { return false }
                      state.issuedWorkflowAction = true
                      return true
                  }) else {
                return .denied(reasonCode: "workflow.review_required", scope: row.id,
                    diagnostic: "The action is outside this reviewed step or already issued. Return to the user.")
            }
        }
        guard requiresProposal else { return nil }
        if row.kind == "inspect" || ["agent.proposal.begin", "agent.proposal.begin_labels", "agent.proposal.cancel", "agent.proposal.retry"].contains(row.id) { return nil }
        // A generic dispatcher is still an action. It cannot hide changeset or
        // direct writes behind discovery/phase changes; ordinary inspections
        // remain exposed individually and retain their engine policy checks.
        return .denied(reasonCode: "collaboration.proposal_required", scope: row.id,
            diagnostic: "This broad design request requires an unapplied proposal. Read the current map, then use agent.proposal.begin; only the user can Apply.")
    }

    /// Set on every run's engine queue to that run's id.
    private static let queueKey = DispatchSpecificKey<UUID>()

    public init(runID: UUID, startingRevision: UInt64) {
        self.runID = runID
        state = Mutex(State(lastKnownRevision: startingRevision))
        queue = DispatchQueue(label: "com.bettercartography.agent.turn.\(runID.uuidString.lowercased())", qos: .userInitiated)
        queue.setSpecific(key: Self.queueKey, value: runID)
    }

    /// Whether the caller runs inside an action slot (on a run's engine queue).
    public static var isOnEngineQueue: Bool { DispatchQueue.getSpecific(key: queueKey) != nil }

    public var lastKnownRevision: UInt64 { state.withLock { $0.lastKnownRevision } }

    /// Runs `body` on the run's serial engine queue; no other call of the run runs an
    /// engine operation meanwhile. `expectedRevision` is `lastKnownRevision` read inside
    /// the slot, so a call sent after another call committed carries that commit's
    /// revision.
    public func withActionSlot<T: Sendable>(_ body: @escaping @Sendable (_ expectedRevision: UInt64) -> T) async -> T {
        await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume(returning: body(self.lastKnownRevision))
            }
        }
    }

    /// `withActionSlot`, blocking the caller. Must not be called from inside a slot.
    public func withActionSlotSync<T>(_ body: (_ expectedRevision: UInt64) -> T) -> T {
        dispatchPrecondition(condition: .notOnQueue(queue))
        return queue.sync { body(lastKnownRevision) }
    }

    /// The next key of the run. `operationID` (an operation id, or a control tool's name)
    /// is recorded in `calls` with it.
    public func nextKey(operationID: String? = nil) -> String {
        state.withLock { state in
            state.index += 1
            let key = OperationKey(runID: runID, index: state.index).description
            if let operationID { state.calls.append((key, operationID)) }
            return key
        }
    }

    /// Every keyed call so far, in execution order (not transcript order: #329 maps keys
    /// to transcript call ids, never by position).
    public var calls: [(key: String, operationID: String)] { state.withLock { $0.calls } }

    /// Records the revision a `success` or `unchanged` outcome reported; the revision
    /// never moves backwards (an inspection finishing after an action reports an older
    /// one).
    public func observe(_ outcome: Outcome) {
        guard let revision = outcome.revision else { return }
        state.withLock { $0.lastKnownRevision = max($0.lastKnownRevision, revision) }
    }

    /// Sets the revision the next turn's context was read at: an explicit set, which may
    /// lower it (an undo elsewhere). Between turns only, through `ToolBridge.beginTurn()`.
    public func resync(to revision: UInt64) {
        state.withLock { $0.lastKnownRevision = revision }
    }
}
