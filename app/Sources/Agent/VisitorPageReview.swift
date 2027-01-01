// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

extension LayoutFrameOverrides {
    /// A proof can still be produced when a frame omits relief. A guided
    /// delivery that promised those layers must stop before file selection.
    static func deliveryFrame(_ frameID: String, pageID: String, engine: Engine,
                              requiring layers: Set<String>, labels: Set<String>) throws -> Self? {
        let items = try JSONDecoder().decode([LayoutArtItem].self, from: Data(engine.artList(pageId: pageID).utf8))
        guard items.contains(where: { $0.id == frameID && $0.kind == .frame && $0.visible && $0.parentID == nil }),
              let frame = LayoutFrameRecord.decode(try engine.artFrameGet(artId: frameID)),
              frame.crs == engine.crs(), let rows = decode(try engine.artFrameOverrides(artId: frameID)) else { return nil }
        let scale = frame.scaleDenominator
        let inRange = Set(engine.listLayers().filter { layer in
            layer.opacity > 0 && scale >= (layer.minScale ?? 0) && scale <= (layer.maxScale ?? .infinity)
        }.map(\.id))
        let labelled = Set(rows.layers.filter { $0.frameLabels && $0.labelsAvailable }.map(\.id))
        guard let visible = rows.visibleLayerIDs(inRange: inRange),
              layers.union(labels).isSubset(of: visible),
              labels.isSubset(of: labelled) else { return nil }
        // The document can already contain pins that the brief never mentioned.
        // Only inspect promised vectors whose labels would be missing from the PDF.
        for row in rows.layers where row.kind == "vector" && layers.contains(row.id) && !labelled.contains(row.id) {
            let overrides = try engine.labelOverrides(layerId: row.id)
            if overrides.contains(where: { !$0.labelOverride.hidden && $0.labelOverride.position != nil }) { return nil }
        }
        return rows
    }
}

/// A live chain of independently authorized runs. Only this window can
/// continue it. A history replay has no destination, grant or next action.
struct VisitorPageReview: Identifiable {
    enum Step: String {
        case relief = "relief-shading", names = "map-typography", frame = "compose-page"
        case furniture = "map-furniture", credits = "source-credits", proof = "page-preflight", pdf = "page-export"

        var prompt: String {
            switch self {
            case .relief: "Soften the mountains so the towns stand out"
            case .names: "Give the towns, rivers and lakes a consistent type system."
            case .frame: "Fit this map on an A4 portrait page"
            case .furniture: "Add a title, legend and kilometre scale"
            case .credits: "Which sources should I credit?"
            case .proof: "Check this page proof"
            case .pdf: "Export this whole page as a PDF"
            }
        }
        var title: String {
            switch self {
            case .relief: "Review softer relief"
            case .names: "Review map typography"
            case .frame: "Fit the map to A4 portrait"
            case .furniture: "Review title, legend and scale"
            case .credits: "Review source credits"
            case .proof: "Check the page proof"
            case .pdf: "Choose PDF destination…"
            }
        }
        var design: Bool { self == .relief || self == .names }
    }

    enum Phase: Equatable {
        case ready, working, proposal(UUID, String), inspect, delivered(String), held(String)
    }
    let id = UUID()
    let origin: MapWorkflowPlan.Origin
    let layers: Set<String>
    let pins: [AgentMapBrief.Label]
    let steps: [Step]
    private(set) var revision: UInt64
    private(set) var index = 0
    private(set) var phase: Phase = .ready
    private(set) var pageID: String?
    private(set) var frameID: String?
    private(set) var approved: OperationKey?
    private var proofInputs: JSONValue?
    var step: Step { steps[index] }
    var prompt: String {
        step == .names ? AgentMapBrief.designPrompt(step.prompt, pins: pins) : step.prompt
    }

    init?(brief: AgentMapBrief, plan: MapWorkflowPlan) {
        guard plan.origin == brief.origin, plan.stop == nil, plan.target == .pagePDF,
              brief.manualSteps.isEmpty, brief.request.purpose == "Visitor map", brief.orientation == "Portrait",
              !["A0","A1","A2","A3","A5","A6"].contains(where: brief.request.medium.contains),
              case .layers(let ids)? = plan.steps.first(where: { $0.id == .map })?.binding,
              !ids.isEmpty, case .elevation(let terrain, _)? = plan.steps.first(where: { $0.id == .elevation })?.binding else { return nil }
        let goal = brief.request.original.lowercased()
        var route: [Step] = []
        if ["soft relief", "softer relief", "soften", "gentle relief"].contains(where: goal.contains) { route.append(.relief) }
        if ["readable", "easy-to-read", "easy to read", "typography", "town names"].contains(where: goal.contains) {
            route.append(.names)
        }
        steps = route + [.frame, .furniture, .credits, .proof, .pdf]
        origin = plan.origin
        pins = brief.pins
        revision = plan.origin.revision
        layers = Set(ids + [terrain])
    }

    mutating func hold(_ reason: String) { phase = .held(reason); approved = nil }
    // A revised title invalidates the proof. Only title content can
    // differ. In particular, the frame, credits, styles, overrides, source
    // identities and document identity must all still match.
    static func proofInputs(_ project: String, pageID: String) -> JSONValue? {
        guard case .object(var root) = try? JSONValue.parse(project),
              case .array(var pages) = root["pages"],
              let pageIndex = pages.firstIndex(where: { $0["id"] == .string(pageID) }),
              case .object(var page) = pages[pageIndex], case .array(var items) = page["items"] else { return nil }
        let titles = items.indices.filter { items[$0]["name"] == .string("Map title") }
        guard titles.count == 1, let titleIndex = titles.first,
              case .object(var title) = items[titleIndex], case .object(var kind) = title["kind"],
              kind["type"] == .string("text"), let content = kind["content"]?.stringValue,
              !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        kind.removeValue(forKey: "content")
        title["kind"] = .object(kind)
        items[titleIndex] = .object(title)
        page["items"] = .array(items)
        pages[pageIndex] = .object(page)
        root["pages"] = .array(pages)
        root.removeValue(forKey: "revision")
        return .object(root)
    }

    mutating func recheckTitle(_ project: String, revision: UInt64) {
        guard step == .pdf, phase == .inspect || phase == .ready, revision > self.revision,
              let pageID, let proofInputs, Self.proofInputs(project, pageID: pageID) == proofInputs,
              let proof = steps.firstIndex(of: .proof) else {
            hold("The map or layout changed. Start a fresh brief and verify credits again.")
            return
        }
        self.revision = revision
        index = proof
        phase = .ready
    }

    mutating func begin(project: String?) {
        guard phase == .ready else { return }
        if step == .proof, let pageID, let project {
            proofInputs = Self.proofInputs(project, pageID: pageID)
        }
        phase = .working
    }
    mutating func keepDesign() {
        guard phase == .ready, step.design else { return }
        index += 1
    }
    mutating func apply(_ operation: String, run: UUID, revision: UInt64) {
        guard phase == .proposal(run, operation), step.design, revision > self.revision else { return }
        self.revision = revision
        index += 1
        phase = .ready
    }
    mutating func inspect() {
        guard phase == .inspect, step == .pdf else { return }
        phase = .ready
    }
    mutating func accept(_ call: AgentToolCompletion) -> Bool {
        guard phase == .working, step == .pdf, let pageID, call.operationID == "export.page.run",
              call.arguments["page_id"] == .string(pageID), call.arguments["format"] == .string("pdf"),
              call.expectedRevision == revision, approved == nil else { return false }
        approved = call.key
        return true
    }

    /// Never promote a model finish, a proposal, or an approval into
    /// evidence of a completed edit or published file.
    mutating func finish(_ summary: AgentRunSummary, run: UUID, result: AgentPageResult?) {
        guard phase == .working else { return }
        guard summary.stage == .completed, !summary.hasInFlightEffect, summary.goal == prompt,
              summary.finalRevision >= revision, let receipt = summary.skillReads.last,
              receipt.observedByModel, receipt.delivery.status == .complete, receipt.key.runID == run,
              receipt.identity.id == step.rawValue, SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }) else {
            hold("The step was not verified. Check History and the current map before continuing.")
            return
        }
        switch step {
        case .relief, .names:
            guard let proposal = summary.stagedProposal, proposal.baseRevision == revision,
                  summary.finalRevision == revision else { hold("Review the current design before continuing."); return }
            phase = .proposal(run, proposal.operationID)
            return
        case .frame, .furniture, .credits:
            guard let result, result.runID == run, result.incarnation == origin.incarnation,
                  result.preflight == nil, result.revision == summary.finalRevision,
                  pageID == nil || pageID == result.pageID, frameID == nil || frameID == result.frameID else {
                hold("Check the page and frame in Layout. A change of target requires a new brief.")
                return
            }
            pageID = result.pageID
            frameID = result.frameID
            phase = .ready
        case .proof:
            guard let pageID, result?.pageID == pageID, result?.preflight != nil,
                  result?.runID == run, summary.finalRevision == revision,
                  let last = summary.toolCompletions.last, last.operationID == "page.preflight.run",
                  case .success(_, let proof, _) = last.outcome, let findings = proof["findings"]?.arrayValue,
                  !findings.contains(where: { $0["severity"] == .string("error") }) else {
                hold("Resolve print blockers in Layout and recheck the page.")
                return
            }
            phase = .inspect
        case .pdf:
            guard let approved, approved.runID == run, let pageID, summary.finalRevision == revision,
                  let last = summary.toolCompletions.last, last.operationID == "job.registry.list",
                  case .success(_, let registry, _) = last.outcome,
                  let jobs = registry["jobs"]?.arrayValue, jobs.count == 1, let record = jobs[0]["record"],
                  record["state"] == .string("completed"), record["idempotency_key"] == .string(approved.description),
                  let job = record["id"]?.stringValue,
                  let output = record["outputs"]?.arrayValue?.first, output["published"] == .bool(true),
                  let path = output["path"]?.stringValue, !path.isEmpty,
                  summary.toolCompletions.contains(where: { call in
                      guard call.key == approved, call.operationID == "export.page.run",
                            case .success(_, let file, _) = call.outcome else { return false }
                      return file["job_id"] == .string(job) && file["page_id"] == .string(pageID)
                          && file["format"] == .string("pdf") && file["file"] == .string(path)
                  }) else {
                hold("Publication is uncertain. Check History and the destination before any new export.")
                return
            }
            phase = .delivered(URL(fileURLWithPath: path).lastPathComponent)
            return
        }
        revision = summary.finalRevision
        index += 1
    }
}

struct BriefPinReminder: View {
    let pins: [AgentMapBrief.Label]

    var body: some View {
        DisclosureGroup("Check pinned names (\(pins.count))") {
            ForEach(pins) { label in
                Text(verbatim: label.text).lineLimit(1).help(label.id)
            }
        }.font(.callout)
    }
}

struct VisitorPageProgress: View {
    let chain: VisitorPageReview
    let model: AgentChatModel
    let document: MapDocument
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Visitor PDF · \(chain.index + 1) of \(chain.steps.count)").font(.headline)
                Spacer()
                Button("Close") { model.closeVisitor(chain.id) }
            }
            if !chain.pins.isEmpty && (chain.step == .names || chain.step == .pdf) {
                BriefPinReminder(pins: chain.pins)
            }
            switch chain.phase {
            case .proposal: Text("Apply the comparison or Discard to stop here.")
            case .working: Text("Check the latest run in History.")
            case .held(let reason): Text(reason)
            case .delivered(let file): Text("Published \(file). Inspect the file, names and credits at trim size.")
            case .ready, .inspect:
                if UInt64(clamping: document.state.revision) != chain.revision {
                    if chain.step == .pdf {
                        Text("The page changed. The previous proof no longer applies.")
                        Button("Recheck a revised title") { model.recheckVisitorTitle(chain.id, document: document) }
                    } else {
                        Text("The map changed. Request a fresh brief and recheck credits and proof.")
                    }
                } else if chain.phase == .inspect {
                    Text("Review warnings, pinned names, river contrast, the key and credits on the A4 proof.")
                    Button("I checked the proof") { model.confirmVisitorProof(chain.id, document: document) }
                } else {
                    Button(chain.step.title) { model.nextVisitor(chain.id, document: document) }
                    if chain.step.design {
                        Button("Keep current treatment") { model.keepVisitorDesign(chain.id, document: document) }
                    }
                }
            }
        }.controlSize(.small)
    }
}
