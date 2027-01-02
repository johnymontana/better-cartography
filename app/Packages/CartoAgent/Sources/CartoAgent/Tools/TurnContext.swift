// Better Cartography — proprietary, see app/LICENSE.
import Dispatch
import Foundation
import Synchronization

/// A host-only restriction on one ordinary run. This grants no permissions.
/// Approval still happens via the original keyed request and engine policy.
public enum WorkflowRunStep: Sendable, Equatable {
    case design(revision: UInt64, replay: ProposalReplay? = nil)
    case png(revision: UInt64, path: String)

    case mapImage(revision: UInt64, operation: String, arguments: JSONValue)

    public func admits(_ operation: String, arguments: String, revision: UInt64) -> Bool {
        switch self {
        case .mapImage(let expected, let id, let payload):
            guard expected == revision, operation == id, ["export.raster.run", "export.svg.run"].contains(id),
                  let path = payload["path"]?.stringValue, let args = try? JSONValue.parse(arguments),
                  let file = args["path"]?.stringValue, path.utf8.elementsEqual(file.utf8),
                  args["terrain_layer"] == nil, args["world_file"] == nil, args["link_images"] == nil else { return false }
            return args.jsonText == payload.jsonText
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
        var mapCheck: MapCheck?
        var reviewedAction: MapCheck.Action?
        var spatialAnalysis: SpatialAnalysis?
        var pageTypography: PageTypography?
        var joinReview = false
        var classificationReview: ThematicGoal.Measure?
        var reliefRequired = false
        var reliefCandidate: String?
        var pageWorkflow: PageComposition.Workflow?
        var arrangement: PageArrangement?
        var workflowStep: WorkflowRunStep?
        var reviewedWidth: ReviewedStrokeWidth?
        var issuedWorkflowAction = false
        var adviceOnly = false
        var names: NamePlacement?
        var labelEvidence = false
        var constraintOnly = false
        var textFrameOnly = false
        var paintOnly = false
        var typography: MapTypography?
        var hierarchy: VisualHierarchy?
        var quiet: QuietBasemap?
        var labelOverlapRequired = false
        var sourceInspection: PhaseRouter.SourceInspection?
        var catalogLookouts = false
        var catalogHealth = false
        var catalogCover = false
        var firmsGoal: (text: String, intent: PhaseRouter.FirmsIntent)?
        var catalogRefresh = false
        var aerialGoal: String?
        var catalogScenes = false
        var sceneGoal: (text: String, landsat: Bool?, unsupported: Bool)?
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
        var recipeCheck: CatalogRecipeCheck?
        var catalogSurvey = false
        var catalogTerrain = false
        var catalogBareEarth = false
        var catalogPlanRequired = false
        var guidedImport = false
        var inspectionOnly = false
        var catalogNamedArea = false
        var catalogMapConfirmed = false
        var index = 0
        var calls: [(key: String, operationID: String)] = []
    }

    /// Only host request routing may tighten this latch. Phase-switch text and
    /// discovery never loosen it for an already admitted run.
    func requireProposal(for request: RoutingRequest, ranking: PhaseRanking) {
        if state.withLock({ $0.catalogPlanRequired || $0.pageWorkflow != nil || $0.sourceInspection != nil || $0.mapCheck != nil }) { return }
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
                if $0.catalogRecipe == nil, let preset = PhaseRouter.requestedRecipe(words) {
                    $0.catalogRecipe = preset
                    $0.recipeCheck = CatalogRecipeCheck(prompt: request.text)
                }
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
                    if $0.sceneGoal == nil {
                        let landsat = words.contains("landsat")
                        let compare = landsat && words.contains("sentinel")
                        // Use the unquoted goal. Keep numeric dates intact, as in catalog_propose.
                        let tokens = lower.replacingOccurrences(of: "sentinel-", with: "sentinel ")
                            .replacingOccurrences(of: "landsat-", with: "landsat ")
                            .split { !$0.isLetter && !$0.isNumber && $0 != "-" && $0 != "/" }
                        let unsupported = zip(tokens, tokens.dropFirst()).contains { name, number in
                            switch name {
                            case "sentinel": return ["1", "1a", "1b", "1c", "1d", "3", "3a", "3b", "4", "5", "5p", "6", "6a", "6b"].contains(number)
                            case "landsat": return ["1", "2", "3", "4", "5", "6", "7"].contains(number)
                            default: return false
                            }
                        }
                        $0.sceneGoal = (request.text, compare ? nil : landsat, unsupported)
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
        if MapForm.matches(request.text) {
            requireInspectionOnly()
            return
        }
        if sourceInspection != nil { return }
        if let inspection = PhaseRouter.sourceInspection(request), !requiresCatalogPlan, !requiresProposal {
            state.withLock { $0.sourceInspection = inspection }
            return
        }
        if RateMapRequest.recognizes(request.text) { requireImportReview() }
        if request.text == RateMapRequest.proof { requireInspectionOnly() }
        if let check = MapCheck.route(request.text) {
            state.withLock {
                if $0.mapCheck == nil && !$0.proposalRequired && !$0.catalogPlanRequired { $0.mapCheck = check }
            }
        }
        if let task = SpatialAnalysis.match(SkillDiscovery.intent(request.text)) {
            state.withLock { if $0.spatialAnalysis == nil { $0.spatialAnalysis = task } }
        }
        if let measure = ThematicGoal.intent(SkillDiscovery.intent(request.text)) {
            state.withLock { $0.classificationReview = measure }
        }
        if AttributeJoin.requestedKey(request.text) != nil {
            state.withLock { $0.joinReview = true }
        }
        if ReliefShading.matches(SkillDiscovery.intent(request.text)) {
            state.withLock {
                $0.reliefRequired = true
                $0.proposalRequired = true
            }
        }
        let style = StyleRequest(request.text)
        let intent = SkillDiscovery.intent(request.text)
        let overlap = PhaseRouter.isLabelOverlapRequest(request)
        let keepPins = overlap && ["keep", "preserve", "leave", "without moving", "don't move"].contains(where: intent.contains)
            && ["pins", "pinned", "manual", "hand-placed", "positions"].contains(where: intent.contains)
        let placement = NamePlacement.matches(intent)
        let diagnostics = SkillDiscovery.asksForLabelEvidence(intent) && !overlap && !placement
        if style.constraintOnly { state.withLock { $0.constraintOnly = true } }
        if style.textFrameOnly { state.withLock { $0.textFrameOnly = true } }
        state.withLock {
            if placement && $0.names == nil { $0.names = NamePlacement() }
            $0.labelEvidence = $0.labelEvidence || diagnostics
            $0.adviceOnly = $0.adviceOnly || style.adviceOnly || diagnostics || keepPins
            if let quiet = style.quiet, $0.quiet == nil { $0.quiet = QuietBasemap(quiet) }
            $0.paintOnly = $0.paintOnly || (style.quiet == nil && style.emphasis && style.preserveLabels)
            if (style.hierarchy || style.symbols) && $0.hierarchy == nil { $0.hierarchy = VisualHierarchy(request: style) }
            if style.typography && $0.typography == nil { $0.typography = MapTypography() }
            $0.typography?.retainGuide(SkillDiscovery.intent(request.text))
        }
        // Only a complete, bounded human setup can select this route. It
        // cannot relax an existing proposal or catalog restriction.
        if let setup = PageComposition.request(request.text) {
            state.withLock {
                if !$0.proposalRequired && !$0.catalogPlanRequired && $0.pageWorkflow == nil { $0.pageWorkflow = setup.workflow }
            }
        }
        requireCatalogPlan(forGoal: request, ranking: ranking)
        requireProposal(for: request, ranking: ranking)
        if PageTypography.matches(SkillDiscovery.intent(request.text)) {
            state.withLock {
                if $0.proposalRequired && $0.pageTypography == nil { $0.pageTypography = PageTypography() }
            }
        }
        if PageArrangement.matches(SkillDiscovery.intent(request.text)) {
            state.withLock {
                if $0.proposalRequired && $0.arrangement == nil { $0.arrangement = PageArrangement() }
            }
        }
    }
    func notePageArrangementRead(_ id: String, outcome: Outcome) {
        guard case let .success(revision, result, _) = outcome else { return }
        state.withLock { $0.arrangement?.note(id, result: result, at: revision) }
    }
    func notePageTypographyRead(_ id: String, arguments: String, outcome: Outcome) {
        guard case let .success(revision, result, _) = outcome else { return }
        state.withLock { $0.pageTypography?.note(id, arguments: arguments, result: result, at: revision) }
    }
    func observePlacement(_ operation: String, arguments: String, outcome: Outcome) {
        guard ["label.override.list", "layer.style.get", "style.sql.check"].contains(operation),
              case .success(let revision, let result, _) = outcome else { return }
        state.withLock { $0.names?.observe(operation, arguments: arguments, result: result, at: revision) }
    }
    var requiresRelief: Bool { state.withLock { $0.reliefRequired } }

    /// While holding the serialized engine slot, allow only the exact
    /// proposal computed by the host. No model turn receives this grant.
    func withReliefCandidate<T>(_ proposed: JSONValue, body: () -> T) -> T {
        dispatchPrecondition(condition: .onQueue(queue))
        let json = proposed.jsonText
        state.withLock { $0.reliefCandidate = json }
        defer { state.withLock { $0.reliefCandidate = nil } }
        return body()
    }

    var pageWorkflow: PageComposition.Workflow? { state.withLock { $0.pageWorkflow } }
    var requiresPageSetup: Bool { pageWorkflow != nil }
    var sourceInspection: PhaseRouter.SourceInspection? { state.withLock { $0.sourceInspection } }

    /// nil selects ordinary routing. An unavailable inspection in a restricted
    /// host scope never expands this route to proposal or action tools.
    func sourceInspectionTools(_ ranking: PhaseRanking) -> [ManifestTool]? {
        guard let inspection = state.withLock({ $0.sourceInspection }) else { return nil }
        return inspections(inspection.tools, ranking)
    }

    /// Only an existing host review and its matching delivered playbook can
    /// replace the generic proposal menu. Phase text alone cannot select it.
    func schemaReviewTools(_ ranking: PhaseRanking, after skill: String?) -> [ManifestTool]? {
        let schema = ["layer.tree.list", "data.layer.describe"]
        if skill == "join-attributes", state.withLock({ $0.joinReview }) {
            return inspections(schema, ranking)
        }
        if let measure = state.withLock({ $0.classificationReview }), skill == measure.skillID {
            return inspections(schema + ["style.thematic.list", "style.thematic.get"], ranking)
        }
        return nil
    }

    private func inspections(_ ids: [String], _ ranking: PhaseRanking) -> [ManifestTool] {
        return ids.compactMap { id in
            guard let tool = ranking.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.isImplemented, tool.row.kind == "inspect" else { return nil }
            return tool
        }
    }

    var requiresAdviceOnly: Bool { state.withLock { $0.adviceOnly } }
    func protectContext(_ answer: String) {
        state.withLock { $0.quiet?.protect(answer) }
    }
    func noteStyleRead(_ id: String, arguments: String, outcome: Outcome) {
        guard ["layer.tree.list", "layer.style.get", "terrain.layer.get", "label.override.list", "data.layer.describe",
               "art.tree.list", "art.frame_override.list"].contains(id),
              case let .success(revision, result, _) = outcome else { return }
        state.withLock {
            $0.typography?.note(id, arguments: arguments, result: result, at: revision)
            $0.quiet?.note(id, arguments: arguments, result: result, at: revision)
            $0.hierarchy?.note(id, arguments: arguments, result: result, at: revision)
        }
    }
    var requiresLabelEvidence: Bool { state.withLock { $0.labelEvidence } }
    var requiresLabelOverlap: Bool { state.withLock { $0.labelOverlapRequired } }
    var requiresProposal: Bool { state.withLock { $0.proposalRequired } }
    var spatialAnalysis: SpatialAnalysis? { state.withLock { $0.spatialAnalysis } }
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

    var mapCheck: MapCheck? { state.withLock { $0.mapCheck } }

    /// Scoped to one synchronous call in the serial action slot. The model
    /// cannot set this value or queue another call inside the slot.
    func withReviewedAction<T>(_ action: MapCheck.Action, _ body: () -> T) -> T {
        state.withLock { $0.reviewedAction = action }
        defer { state.withLock { $0.reviewedAction = nil } }
        return body()
    }

    func requireWorkflowStep(_ step: WorkflowRunStep) {
        state.withLock {
            $0.workflowStep = step
            if case .design = step { $0.proposalRequired = true }
        }
    }

    var workflowStep: WorkflowRunStep? { state.withLock { $0.workflowStep } }

    func requireWidthProposal(_ width: ReviewedStrokeWidth) {
        state.withLock {
            $0.reviewedWidth = width
            $0.proposalRequired = true
        }
    }

    var reviewedWidth: ReviewedStrokeWidth? { state.withLock { $0.reviewedWidth } }

    func reviewArguments(for operation: String, json: String) -> String {
        guard operation == "agent.proposal.begin" else { return json }
        if let reviewedWidth { return reviewedWidth.scopedArguments(json) }
        guard case .design(_, .some) = workflowStep else { return json }
        return ProposalReplay.canonicalArguments(json)
    }

    func requireInspectionOnly() { state.withLock { $0.inspectionOnly = true } }
    var inspectionOnly: Bool { state.withLock { $0.inspectionOnly } }

    func requireImportReview() { state.withLock { $0.guidedImport = true } }
    var requiresImportReview: Bool { state.withLock { $0.guidedImport } }

    func collaborationRefusal(row: CapabilityRow, argumentsJSON: String,
                              pageEdit: PageComposition.Edit? = nil) -> Outcome? {
        if let inspection = state.withLock({ $0.sourceInspection }) {
            guard inspection.tools.contains(row.id), row.kind == "inspect", row.isImplemented else {
                return .denied(reasonCode: inspection == .rights ? "catalog.rights_only" : "catalog.footprints_only",
                    scope: row.id, diagnostic: "Inspect the selected layer’s saved source only. Do not request a new search or Add.")
            }
            if row.id == "catalog.source.describe",
               (try? JSONValue.parse(argumentsJSON))?[inspection.rawValue]?.boolValue != true {
                return .denied(reasonCode: "catalog.selection_required", scope: row.id,
                    diagnostic: "Use the single current layer_id from host.selection.get with \(inspection.rawValue) set to true.")
            }
        }
        if let pageWorkflow, row.kind != "inspect" {
            guard let pageEdit, pageEdit.operation == row.id,
                  pageWorkflow.edits.contains(row.id),
                  pageEdit.revision == lastKnownRevision,
                  pageEdit.arguments.jsonText == (try? JSONValue.parse(argumentsJSON))?.jsonText else {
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
        if row.kind != "inspect", let quiet = state.withLock({ $0.quiet }) {
            let issue = row.id == "agent.proposal.begin" ? quiet.refusal(argumentsJSON, at: lastKnownRevision)
                : "Review the background in one proposal before applying any style change."
            if let issue { return .denied(reasonCode: "style.quiet_basemap", scope: row.id, diagnostic: issue) }
        }
        if row.kind != "inspect", let priority = state.withLock({ $0.hierarchy }),
           row.id != "agent.proposal.begin" || !priority.permits(argumentsJSON, at: lastKnownRevision) {
            if priority.request.symbols {
                return .denied(reasonCode: "style.symbols", scope: row.id,
                    diagnostic: "Inspect named symbols before proposing constant widths, dashes, marker shapes or sizes. Keep classes and geometry unchanged.")
            }
            return .denied(reasonCode: "style.hierarchy", scope: row.id,
                diagnostic: "Inspect the visible, unlocked subjects and propose paint, nonzero opacity or blend only. Confirm any missing target.")
        }
        if row.kind != "inspect", let typography = state.withLock({ $0.typography }),
           row.id != "agent.proposal.begin" || !typography.permits(argumentsJSON, at: lastKnownRevision) {
            return .denied(reasonCode: "style.typography", scope: row.id,
                diagnostic: "Read current label styles and overrides. Propose one supported type patch per layer. Preserve the family, guide, names and pins.")
        }
        if row.kind != "inspect", let names = state.withLock({ $0.names }),
           row.id != "agent.proposal.begin" || !names.permits(argumentsJSON, at: lastKnownRevision) {
            return .denied(reasonCode: "labels.scale_rules", scope: row.id,
                diagnostic: "Inspect unlabelled rules and overrides. Check both name expressions. Stage only two disjoint label rules for each layer.")
        }
        if requiresAdviceOnly, row.kind != "inspect" {
            return .denied(reasonCode: "style.advice_only", scope: row.id,
                diagnostic: "The user asked for advice. Inspect the current map and explain the choices without staging or editing.")
        }
        if row.kind != "inspect", let width = reviewedWidth {
            guard row.id == "agent.proposal.begin", width.permits(argumentsJSON, at: lastKnownRevision) else {
                return .denied(reasonCode: "style.reviewed_width", scope: row.id,
                    diagnostic: "Preview only the reviewed stroke width on its original layer at the reviewed revision.")
            }
        } else if state.withLock({ $0.paintOnly }), row.kind != "inspect",
           row.id != "agent.proposal.begin" || !StyleRequest.onlyFeaturePaint(argumentsJSON) {
            return .denied(reasonCode: "style.preserve_labels", scope: row.id,
                diagnostic: "Propose only the requested feature paint with style.simple.set. Leave labels and manual overrides intact.")
        }
        if inspectionOnly, row.kind != "inspect" {
            return .denied(reasonCode: "workflow.review_required", scope: row.id,
                           diagnostic: "This request permits advice only. Leave any change to explicit user review.")
        }
        if requiresImportReview, row.id != "layer.tree.list" {
            return .denied(reasonCode: "workflow.review_required", scope: row.id,
                diagnostic: "Choose the local file and confirm the import in native review.")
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
            if let check = state.withLock({ $0.recipeCheck }),
               args?["recipe_plan_id"]?.stringValue != check.planID || args?["job_id"]?.stringValue != check.jobID {
                return .denied(reasonCode: "catalog.preserve_request", scope: row.id,
                    diagnostic: "Check the exact recipe_plan_id and job_id supplied by the user before reporting the result.")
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
        // Only an explicit comparison permits calls for both collections.
        if ["catalog.scene.get", "catalog.proposal.get"].contains(row.id),
           state.withLock({ $0.sceneGoal?.unsupported == true }) {
            return .denied(reasonCode: "catalog.scene_mission", scope: row.id,
                diagnostic: "This scene review covers Sentinel-2 and Landsat 8 or 9. Review another mission separately.")
        }
        if row.id == "catalog.scene.get", let landsat = state.withLock({ $0.sceneGoal?.landsat }),
           ((try? JSONValue.parse(argumentsJSON))?["landsat"]?.boolValue ?? false) != landsat {
            return .denied(reasonCode: landsat ? "catalog.landsat_evidence" : "catalog.scene_evidence", scope: row.id,
                diagnostic: landsat ? "Set landsat to true to inspect Landsat scenes, host and payer requirements."
                                    : "Omit landsat to inspect the reviewed Sentinel-2 scenes and masks.")
        }
        if row.id == "catalog.proposal.get", let goal = state.withLock({ $0.sceneGoal }),
           (try? JSONValue.parse(argumentsJSON))?["text"]?.stringValue != goal.text {
            return .denied(reasonCode: goal.landsat == true ? "catalog.landsat_goal" : "catalog.scene_goal", scope: row.id,
                diagnostic: "Keep the original scene request. The user reviews the scene, dates and access before Add.")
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
        if row.kind != "inspect", workflowStep != nil || reviewedWidth != nil {
            guard workflowStep?.admits(row.id, arguments: argumentsJSON, revision: lastKnownRevision) != false,
                  state.withLock({ state in
                      if state.issuedWorkflowAction { return false }
                      state.issuedWorkflowAction = true
                      return true
                  }) else {
                return .denied(reasonCode: "workflow.review_required", scope: row.id,
                    diagnostic: "The action is outside this reviewed step or already issued. Return to the user.")
            }
        }
        if requiresRelief, row.kind != "inspect" {
            guard row.id == "agent.proposal.begin", let candidate = state.withLock({ $0.reliefCandidate }),
                  (try? JSONValue.parse(argumentsJSON))?.jsonText == candidate else {
                return .denied(reasonCode: "terrain.relief_review", scope: row.id,
                    diagnostic: "Only a verified relief comparison can be staged. Do not change other layers.")
            }
        }
        if state.withLock({ $0.joinReview }), !["layer.tree.list", "data.layer.describe"].contains(row.id) {
            return .denied(reasonCode: "join.review_required", scope: row.id,
                diagnostic: "Inspect the selected layer schema. The user chooses the table and confirms the keys in Join Table.")
        }
        if state.withLock({ $0.classificationReview != nil }), row.kind != "inspect" {
            return .denied(reasonCode: "classification.review_required", scope: row.id,
                diagnostic: "Check the layer with data.layer.describe. Preview and Apply need native classification review.")
        }
        if let task = spatialAnalysis, !task.inspections.contains(row.id) || row.kind != "inspect" {
            return .denied(reasonCode: "analysis.review_required", scope: row.id,
                diagnostic: "Inspect only. Review any new output in Geoprocessing before adding it.")
        }
        if let mapCheck, row.kind != "inspect" || mapCheck == .reliability {
            guard let action = state.withLock({ $0.reviewedAction }), mapCheck.allows(action.id),
                  action.id == row.id, action.revision == lastKnownRevision,
                  action.arguments.jsonText == (try? JSONValue.parse(argumentsJSON))?.jsonText else {
                return .denied(reasonCode: "map.check_review_required", scope: row.id)
            }
        }
        guard requiresProposal else { return nil }
        if row.kind != "inspect", let review = state.withLock({ $0.arrangement }),
           row.id != "agent.proposal.begin" || !review.permits(argumentsJSON, at: lastKnownRevision) {
            return .denied(reasonCode: "page.placement_review", scope: row.id,
                diagnostic: "Inspect both frames, legend, scale, selection, margins and preflight. Propose translations only, clear of all other artwork. Resolve missing links or an unsuitable inset in Layout.")
        }
        if row.kind != "inspect", let review = state.withLock({ $0.pageTypography }),
           row.id != "agent.proposal.begin" || !review.permits(argumentsJSON, at: lastKnownRevision) {
            return .denied(reasonCode: "page.typography_review", scope: row.id,
                diagnostic: "Inspect the page, selection, title, layout and fonts. Propose two distinct sizes or weights on that one title. Resolve missing fonts and overset in Layout.")
        }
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
