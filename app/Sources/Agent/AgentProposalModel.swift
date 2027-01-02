// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Observation

struct AgentProposalRecord: Decodable, Sendable, Equatable {
    struct Step: Decodable, Sendable, Equatable {
        let operation: String
        let path: String
        let before: JSONValue
        let after: JSONValue?
        let layerID: String?
        var arguments: JSONValue? = nil
        enum CodingKeys: String, CodingKey { case operation, path, before, after, arguments; case layerID = "layer_id" }
    }
    let operationID: String
    let title: String
    let rationale: String
    let documentID: String
    let baseRevision: UInt64
    let state: String
    let steps: [Step]
    let alternativeSteps: [Step]?
    let chosenVariant: String?
    var committedRevision: UInt64? = nil
    var allSteps: [Step] { steps + (alternativeSteps ?? []) }
    var isLayout: Bool { steps.first?.path.hasPrefix("/pages/") == true }
    var targets: Set<String> { Self.targets(of: allSteps) }
    func displayedSteps(_ variant: String) -> [Step] {
        (chosenVariant ?? variant) == "B" ? alternativeSteps ?? steps : steps
    }
    static func targets(of steps: [Step]) -> Set<String> {
        Set(steps.compactMap { step -> String? in
            if let layer = step.layerID { return layer }
            if step.path == "/view/extent" { return step.path }
            let parts = step.path.split(separator: "/")
            guard parts.count == 4, parts[0] == "pages" else { return nil }
            return String(parts[1]) + ":" + String(parts[2])
        })
    }
    enum CodingKeys: String, CodingKey {
        case title, rationale, state, steps
        case committedRevision = "committed_revision"
        case alternativeSteps = "alternative_steps", chosenVariant = "chosen_variant"
        case operationID = "operation_id", documentID = "document_id", baseRevision = "base_revision"
    }
}

/// The proposal a staging completion carries. A label repair (#47) carries one
/// only when it reports proposal_ready with label.override.set steps on the
/// layers it was asked to repair; no_change and unresolved reports stage nothing.
enum AgentStagedProposal {
    static func decode(_ completion: AgentToolCompletion) -> AgentProposalRecord? {
        guard case .success(_, let result, _) = completion.outcome else { return nil }
        let decoder = JSONDecoder()
        if completion.operationID == "agent.proposal.begin_labels" {
            struct Report: Decodable { let state: String; let proposal: AgentProposalRecord? }
            let arguments = completion.arguments.objectValue
            guard let report = try? decoder.decode(Report.self, from: Data(result.jsonText.utf8)),
                  report.state == "proposal_ready", let record = report.proposal, record.state == "previewing",
                  record.operationID == arguments?["operation_id"]?.stringValue,
                  let targets = arguments?["layer_ids"]?.arrayValue?.compactMap(\.stringValue),
                  !record.steps.isEmpty,
                  record.steps.allSatisfy({ $0.operation == "label.override.set" && $0.layerID.map(targets.contains) == true })
            else { return nil }
            return record
        }
        guard ["agent.proposal.begin", "agent.proposal.cancel"].contains(completion.operationID) else { return nil }
        return try? decoder.decode(AgentProposalRecord.self, from: Data(result.jsonText.utf8))
    }
}

struct ProposalRequestContext: Sendable, Equatable {
    let humanRequest: String
    let runID: UUID
    let documentID: String
    let incarnation: String
    let targetLayerIDs: [String]
    var widthDraftID: UUID?
}
private struct ProposalRowRevertRequest: Encodable {
    let operationID: String
    let proposalOperationID: String
    let rowID: UInt32
    let expectedRevision: UInt64
    enum CodingKeys: String, CodingKey {
        case operationID = "operation_id", proposalOperationID = "proposal_operation_id", rowID = "row_id", expectedRevision = "expected_revision"
    }
}
struct AgentProposalStatus: Decodable, Sendable {
    struct Row: Decodable, Sendable, Identifiable {
        let rowID: UInt32
        let operation: String
        let layerID: String?
        let path: String
        let before: JSONValue
        let after: JSONValue?
        let revertState: String
        let conflicts: [JSONValue]
        var id: UInt32 { rowID }
        enum CodingKeys: String, CodingKey {
            case operation, path, before, after, conflicts
            case rowID = "row_id", layerID = "layer_id", revertState = "revert_state"
        }
    }
    let record: AgentProposalRecord
    let currentRevision: UInt64
    let validity: String
    let reason: String?
    let rows: [Row]
    enum CodingKeys: String, CodingKey { case record, validity, reason, rows; case currentRevision = "current_revision" }
}

/// Engine status owns staleness and row identity. This adapter never constructs
/// an inverse or makes a stale image current by changing its revision label.
@MainActor @Observable
final class AgentProposalModel {
    private weak var document: MapDocument?
    private(set) var record: AgentProposalRecord?
    private(set) var status: AgentProposalStatus?
    private(set) var requestContext: ProposalRequestContext?
    private(set) var beforeImage: NSImage?
    private(set) var afterImage: NSImage?
    private(set) var alternativeImage: NSImage?
    var selectedVariant = "A"
    var comparesVariants: Bool { record?.alternativeSteps != nil }
    var applyTitle: String { comparesVariants ? "Apply " + selectedVariant : "Apply" }
    var shownChanges: [AgentProposalDisplayChange] {
        record?.displayChanges(variant: selectedVariant) ?? []
    }
    private(set) var isBusy = false
    private(set) var message: String?
    private var lastApplyFailure: String?
    private(set) var refreshReview: ProposalRefreshReview?
    private var lockObservation: NSKeyValueObservation?
    private(set) var locked = false
    var isCardVisible = false {
        didSet { if oldValue != isCardVisible { visibility = UUID() } }
    }
    var showingAfter = true
    var interactionBounds = CGRect.zero
    private var incarnation: String?
    private var request = UUID()
    private var task: Task<Void, Never>?
    private var control: AgentRunControl?
    private var labelBaseline: JSONValue?
    private var titlePreparation: AgentRunControl?
    private(set) var stoppingTitle = false

    // A manual comparison has its own read operation. Never stop the
    // conversation, a discard, or an admitted Apply from this button.
    var canStopTitle: Bool {
        isBusy && !applying && !stoppingTitle && titlePreparation != nil && titlePreparation === control
    }
    func stopTitlePreview() {
        guard canStopTitle, let titlePreparation else { return }
        stoppingTitle = true
        titlePreparation.stop()
    }

    private func finishTitleRead(_ owned: AgentRunControl) {
        guard titlePreparation === owned else { return }
        titlePreparation = nil
        if stoppingTitle {
            beforeImage = nil; afterImage = nil; alternativeImage = nil
            message = "Preview stopped. Your title is unchanged. Retry or discard the comparison."
            stoppingTitle = false
        }
    }
    private(set) var requiredTargetsMismatch = false

    func blockConflictingReply(run: UUID) {
        guard hasProposal, requestContext?.runID == run else { return }
        requiredTargetsMismatch = true
        message = "The reply named a different target. Inspect the original selection and discard this proposal."
    }
    private var revertRequests: [UInt32: String] = [:]
    private(set) var originalNames: [String: String] = [:]
    private(set) var manualTitle: ProofTitleTarget?

    init(document: MapDocument) {
        self.document = document
        locked = document.isLocked
        lockObservation = document.observe(\.isLocked, options: [.new]) { [weak self] _, _ in
            Task { @MainActor in
                guard let self, let document = self.document else { return }
                self.locked = document.isLocked
            }
        }
    }
    #if DEBUG
    /// Read-only completion of the actual owned task; tests cannot cancel it or
    /// replace its engine result through this snapshot.
    func pendingRefreshCompletionForTesting() -> (@Sendable () async -> Void)? {
        guard let pending = task else { return nil }
        return { await pending.value }
    }
    #endif
    var hasProposal: Bool { record?.state == "previewing" }
    var hasAppliedCard: Bool { record?.state == "applied" }
    var hasCard: Bool { hasProposal || hasAppliedCard }
    enum Presentation { case none, prepared, comparing, parked, stale, applying, applied }
    private(set) var applying = false
    private var revisionMatches: Bool {
        guard let document, let record, let status else { return false }
        let revision = UInt64(clamping: document.state.revision)
        return status.currentRevision == revision && record.baseRevision == revision
    }
    var hasPreparedComparison: Bool {
        hasProposal && status?.validity == "current" && revisionMatches && !requiredTargetsMismatch &&
            beforeImage != nil && afterImage != nil && (!comparesVariants || alternativeImage != nil)
    }
    var presentation: Presentation {
        if applying { return .applying }
        if hasAppliedCard { return .applied }
        guard hasProposal else { return .none }
        if isOutOfDate || status?.validity == "refresh_required" || (status != nil && !revisionMatches) { return .stale }
        if !isCardVisible { return .parked }
        return hasPreparedComparison ? .comparing : .prepared
    }
    /// Only visible comparison pixels own map input. Retain prepared images
    /// when parked, but never display a previous revision after a manual edit.
    var hasComparison: Bool { isCardVisible && hasPreparedComparison }
    struct Review: Equatable {
        let request: UUID
        let visibility: UUID
        let proposal: String
        let variant: String
    }
    private var visibility = UUID()
    var review: Review? {
        guard canApply, let record else { return nil }
        return Review(request: request, visibility: visibility, proposal: record.operationID, variant: selectedVariant)
    }
    func apply(review displayed: Review?) async {
        guard let displayed, displayed == review else { return }
        await apply()
    }
    var image: NSImage? {
        guard hasComparison else { return nil }
        if !showingAfter { return beforeImage }
        return comparesVariants && selectedVariant == "B" ? alternativeImage : afterImage
    }
    var canApply: Bool {
        hasComparison && !isBusy && !locked && document?.isLocked == false
    }
    var isOutOfDate: Bool { requiredTargetsMismatch || status?.validity == "out_of_date" }
    var badge: String {
        if hasAppliedCard {
            if let choice = record?.chosenVariant { return "Applied \(choice) — review changes" }
            return "Applied — review changes"
        }
        if applying { return "Applying" }
        if isOutOfDate { return "Out of date" }
        if !isBusy && presentation == .stale { return "Map changed" }
        if !isCardVisible { return "Resume proposal" }
        if status?.validity == "refresh_required" { return isBusy ? "Updating preview" : "Preview needs refresh" }
        return "Previewing — not applied"
    }
    func refreshBinding() {
        guard let document, let record else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        if lifecycle.isClosed() || lifecycle.documentId() != record.documentID || lifecycle.incarnationId() != incarnation { invalidate(); return }
        if !isBusy && status?.currentRevision != UInt64(max(0, document.state.revision)) { refreshStatus() }
    }
    func showCard() { refreshBinding(); if hasCard { isCardVisible = true } }
    func hideCard() { isCardVisible = false }
    func invalidate() {
        request = UUID(); control?.stop(); control = nil; task?.cancel(); task = nil
        lastApplyFailure = nil; refreshReview = nil; originalNames.removeAll()
        manualTitle = nil; titlePreparation = nil; stoppingTitle = false
        labelBaseline = nil
        record = nil; status = nil; requestContext = nil; beforeImage = nil; afterImage = nil; alternativeImage = nil
        isCardVisible = false; isBusy = false; applying = false; message = nil; requiredTargetsMismatch = false; revertRequests = [:]
    }
    func accept(_ completion: AgentToolCompletion, expectedIncarnation: String? = nil, context: ProposalRequestContext? = nil) {
        guard let document, let next = AgentStagedProposal.decode(completion) else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.documentId() == next.documentID,
              expectedIncarnation == nil || expectedIncarnation == lifecycle.incarnationId() else { return }
        if completion.operationID == "agent.proposal.cancel" {
            guard next.state == "discarded", next.operationID == record?.operationID,
                  next.documentID == record?.documentID, lifecycle.incarnationId() == incarnation else { return }
            invalidate(); return
        }
        guard ["agent.proposal.begin", "agent.proposal.begin_labels"].contains(completion.operationID), next.state == "previewing" else { return }
        let baseline: JSONValue?
        if completion.operationID == "agent.proposal.begin_labels",
           case .success(_, let payload, _) = completion.outcome {
            baseline = payload["preview"]
        } else { baseline = nil }
        adoptPreview(next, context: context?.runID == completion.key.runID ? context : nil,
                     title: nil, baseline: baseline)
    }

    /// This is a user-authored preview on the local engine, with no runner,
    /// model, transcript or synthetic assistant turn.
    func compareTitle(_ target: ProofTitleTarget, pair: ProofTitlePair) async {
        guard !hasProposal, !isBusy, let document, !document.proposalModel.hasProposal else { return }
        guard !document.isLocked, !document.hasRegisteredDrafts else {
            message = document.isLocked ? "Unlock the document to compare titles." : "Finish the current edit before comparing titles."
            return
        }
        let engine = document.engine
        let lifecycle = engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.incarnationId() == target.owner,
              engine.revision() == target.revision else {
            message = "The page changed. Select the title again."
            return
        }
        let id = UUID().uuidString.lowercased()
        let arguments = pair.request(for: target, operation: id).jsonText
        let token = request
        isBusy = true
        message = nil
        defer { if request == token { isBusy = false } }
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                try engine.invoke(operationId: "agent.proposal.begin", argumentsJson: arguments,
                                  expectedRevision: target.revision, idempotencyKey: nil)
            }.value
            guard request == token, !lifecycle.isClosed(),
                  engine.documentLifecycleControl().incarnationId() == target.owner else { return }
            let outcome = Outcome.decode(result)
            guard case .success(_, let value, _) = outcome else { message = Self.description(outcome); return }
            let next = try JSONDecoder().decode(AgentProposalRecord.self, from: Data(value.jsonText.utf8))
            guard next.operationID == id, next.targets == ["art:" + target.id], next.isLayout,
                  next.documentID == lifecycle.documentId(), next.baseRevision == target.revision else {
                message = "The comparison does not match this title."
                return
            }
            adoptPreview(next, context: nil, title: target)
            await task?.value
        } catch { if request == token { message = error.localizedDescription } }
    }

    private func adoptPreview(_ next: AgentProposalRecord, context: ProposalRequestContext?,
                              title: ProofTitleTarget?, baseline: JSONValue? = nil) {
        guard let document else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        manualTitle = title; titlePreparation = nil; stoppingTitle = false
        control?.stop(); control = nil; task?.cancel(); task = nil; request = UUID()
        // The retired task cannot clear busy after its request token changes.
        // Reset that presentation ownership before starting the accepted refresh.
        isBusy = false; applying = false; lastApplyFailure = nil; refreshReview = nil
        selectedVariant = "A"
        record = next; status = nil; incarnation = lifecycle.incarnationId(); showingAfter = true; isCardVisible = true
        labelBaseline = baseline
        beforeImage = nil; afterImage = nil; alternativeImage = nil; message = nil; revertRequests = [:]
        requestContext = context.flatMap { value in
            value.documentID == next.documentID && value.incarnation == incarnation ? value : nil
        }
        let actual = next.targets
        originalNames.removeAll()
        for layer in document.engine.listLayers() where actual.contains(layer.id) {
            originalNames[layer.id] = layer.name
        }
        if next.isLayout {
            for page in LayoutPageSummary.decodeList(document.engine.pageList()).0 where actual.contains("setup:" + page.id) {
                originalNames["setup:" + page.id] = page.name
            }
            if let json = try? document.engine.artList(pageId: nil) {
                for item in LayoutArtItem.decodeList(json) where actual.contains("art:" + item.id) {
                    originalNames["art:" + item.id] = item.name
                }
            }
        }
        requiredTargetsMismatch = requestContext.map { Set($0.targetLayerIDs) != actual } ?? false
        if requiredTargetsMismatch { message = "The new proposal changed its target identities. Keep current, Discard, and clarify the original targets." }
        refreshStatus()
    }
    private func isCurrent(_ token: UUID, _ id: String) -> Bool {
        guard let document, request == token, record?.operationID == id else { return false }
        let lifecycle = document.engine.documentLifecycleControl()
        return !lifecycle.isClosed() && lifecycle.documentId() == record?.documentID && lifecycle.incarnationId() == incarnation
    }
    private func newControl(_ operations: [String]) throws -> AgentRunControl {
        guard let document, let record else { throw CancellationError() }
        return try document.engine.beginAgentRunScoped(documentId: record.documentID,
            allowedOperationIds: operations, refuseConstrainedMutations: false)
    }
    private nonisolated static func invoke(_ engine: Engine, _ control: AgentRunControl, _ operation: String, _ arguments: JSONValue) async throws -> Outcome {
        let text = try await Task.detached {
            try engine.invokeAgentControlled(control: control, operationId: operation, argumentsJson: arguments.jsonText, expectedRevision: nil, idempotencyKey: nil)
        }.value
        return Outcome.decode(text)
    }
    private static func decodeStatus(_ outcome: Outcome) throws -> AgentProposalStatus {
        guard case .success(_, let payload, _) = outcome else { throw NSError(domain: "BetterCartography.Proposal", code: 1, userInfo: [NSLocalizedDescriptionKey: description(outcome)]) }
        return try JSONDecoder().decode(AgentProposalStatus.self, from: Data(payload.jsonText.utf8))
    }
    private func adopt(_ next: AgentProposalStatus) {
        status = next; record = next.record
        if requiredTargetsMismatch { return }
        refreshReview = nil
        if next.validity == "out_of_date", hasProposal, let document, requestContext != nil {
            refreshReview = ProposalRefreshReview(status: next, engine: document.engine)
        }
        message = refreshReview?.summary ?? next.reason ?? lastApplyFailure
        if next.validity != "current" || next.record.state != "previewing" { beforeImage = nil; afterImage = nil; alternativeImage = nil }
    }
    /// Inspect the same frozen region after Apply. Never present the search's
    /// prediction as a measurement or rely on the last interactive canvas.
    private func compareAppliedLabels(_ engine: Engine, _ owned: AgentRunControl, token: UUID,
                                      id: String, revision: UInt64, baseline: JSONValue) async throws {
        guard let width = baseline["width"], let height = baseline["height"],
              let extent = baseline["extent"], let previous = baseline["collision_count"] else { return }
        let args: JSONValue = .object(["width": width, "height": height, "extent": extent])
        let preview = try await Self.invoke(engine, owned, "label.preview.render", args)
        guard isCurrent(token, id) else { return }
        guard case .success(revision, let value, _) = preview,
              let record = value["preview"], let previewID = record["preview_id"],
              record["extent"] == extent, record["crs"] == baseline["crs"],
              record["width"] == width, record["height"] == height else {
            message = "Labels applied. Check a fresh preview to confirm the result."
            return
        }
        let report = try await Self.invoke(engine, owned, "label.placed.list", .object(["preview_id": previewID]))
        guard isCurrent(token, id) else { return }
        guard case .success(revision, let result, _) = report, result["preview"] == record,
              let measured = record["collision_count"], let unplaced = result["placement"]?["unplaced"],
              UInt64(clamping: document?.state.revision ?? 0) == revision else {
            message = "The map changed or the new report is unavailable. Check labels again."
            return
        }
        message = "Measured glyph overlaps \(previous.jsonText) → \(measured.jsonText). \(unplaced.jsonText) unplaced at \(width.jsonText) × \(height.jsonText)."
    }

    func refreshStatus() {
        guard !isBusy, let document, let record else { return }
        let engine = document.engine; let id = record.operationID; let token = request
        guard isCurrent(token, id) else { invalidate(); return }
        var scope = ["agent.proposal.check", "agent.proposal.retry", "agent.proposal.preview"] + record.allSteps.map(\.operation)
        if labelBaseline != nil { scope += ["label.preview.render", "label.placed.list"] }
        do {
            let owned = try newControl(scope); control = owned; isBusy = true
            if hasProposal { beforeImage = nil; afterImage = nil; alternativeImage = nil }
            if manualTitle != nil && hasProposal { titlePreparation = owned }
            task = Task { [weak self] in
                defer { self?.finishTitleRead(owned); owned.stop() }
                do {
                    let status = try Self.decodeStatus(await Self.invoke(engine, owned, "agent.proposal.check", .object(["operation_id": .string(id)])))
                    guard let self, isCurrent(token, id) else { return }
                    adopt(status)
                    if hasAppliedCard, let baseline = labelBaseline {
                        labelBaseline = nil
                        if status.currentRevision == record.baseRevision + 1 {
                            try await compareAppliedLabels(engine, owned, token: token, id: id,
                                                           revision: status.currentRevision, baseline: baseline)
                        } else {
                            message = "Map revision changed. Check labels again."
                        }
                    }
                    if status.validity == "refresh_required", !requiredTargetsMismatch {
                        beforeImage = nil; afterImage = nil; alternativeImage = nil
                        let replacementID = UUID().uuidString.lowercased()
                        let args: JSONValue = .object(["operation_id": .string(id), "replacement_operation_id": .string(replacementID),
                            "base_revision": .number(Double(status.currentRevision)), "preview": previewOptions()])
                        let outcome = try await Self.invoke(engine, owned, "agent.proposal.retry", args)
                        guard isCurrent(token, id) else { return }
                        guard case .success(_, let payload, _) = outcome,
                              let next = try? JSONDecoder().decode(AgentProposalRecord.self, from: Data(payload.jsonText.utf8)), next.operationID == replacementID,
                              next.documentID == record.documentID, next.state == "previewing" else {
                            message = Self.description(outcome); isBusy = false; return
                        }
                        if let run = requestContext?.runID {
                            document.activeChat?.workflowDeclined(id, run: run)
                        }
                        self.record = next
                        let refreshed = try Self.decodeStatus(await Self.invoke(engine, owned, "agent.proposal.check", .object(["operation_id": .string(replacementID)])))
                        guard isCurrent(token, replacementID) else { return }
                        adopt(refreshed)
                    }
                    guard let currentID = self.record?.operationID, isCurrent(token, currentID) else { return }
                    if self.status?.validity == "current", hasProposal, !requiredTargetsMismatch {
                        try await loadPreview(engine, owned, token: token, id: currentID)
                    }
                    if isCurrent(token, currentID) { isBusy = false; control = nil }
                } catch {
                    if let self, request == token, let currentID = self.record?.operationID, isCurrent(token, currentID) {
                        // A failed eligibility read cannot keep advertising old
                        // Available rows. Retain the applied card as history,
                        // with its actual error and no compensating actions.
                        if hasAppliedCard { self.status = nil }
                        isBusy = false; control = nil; message = error.localizedDescription
                    }
                }
            }
        } catch { message = error.localizedDescription }
    }
    private func previewOptions() -> JSONValue {
        let size = document?.state.canvasSize ?? .init(width: 640, height: 480)
        let factor = min(1, 1024 / max(1, max(size.width, size.height)))
        return .object(["width": .number(Double(max(1, Int(size.width * factor)))), "height": .number(Double(max(1, Int(size.height * factor)))), "extent": .null])
    }
    private func loadPreview(_ engine: Engine, _ owned: AgentRunControl, token: UUID, id: String) async throws {
        guard case .object(var arguments) = previewOptions() else { return }
        arguments.removeValue(forKey: "extent"); arguments["operation_id"] = .string(id)
        let outcome = try await Self.invoke(engine, owned, "agent.proposal.preview", .object(arguments))
        guard isCurrent(token, id) else { return }
        guard case .success(_, let payload, _) = outcome,
              let before = payload["before_png_base64"]?.stringValue.flatMap({ Data(base64Encoded: $0) }),
              let after = payload["after_png_base64"]?.stringValue.flatMap({ Data(base64Encoded: $0) }),
              let beforeImage = NSImage(data: before), let afterImage = NSImage(data: after) else {
            message = Self.description(outcome); return
        }
        if comparesVariants {
            guard let data = payload["alternative_png_base64"]?.stringValue.flatMap({ Data(base64Encoded: $0) }),
                  let image = NSImage(data: data) else {
                message = "Treatment B could not be displayed. Retry the preview."
                return
            }
            alternativeImage = image
        }
        if record?.isLayout == true {
            var seen = Set<String>()
            let notes = (payload["warnings"]?.arrayValue ?? []).compactMap { $0.stringValue }
                .filter { seen.insert($0).inserted }
            message = notes.isEmpty ? nil : notes.joined(separator: "\n")
        }
        self.beforeImage = beforeImage; self.afterImage = afterImage
    }
    func apply() async {
        guard isCardVisible, hasProposal, !isBusy, let document, let record else { return }
        guard canApply else {
            if !revisionMatches && !requiredTargetsMismatch {
                message = "The map changed. Review the latest proposal before applying."
            }
            return
        }
        let token = request; let id = record.operationID
        guard isCurrent(token, id) else { invalidate(); return }
        let lifecycle = document.engine.documentLifecycleControl()
        lastApplyFailure = nil
        do {
            try document.flushPendingDocumentEdits()
            guard isCurrent(token, id) else { invalidate(); return }
            guard canApply, document.engine.revision() == record.baseRevision else {
                message = "The map changed. Review the latest proposal before applying."
                return
            }
            let admission = try document.beginNativeEngineEdit(expectedHistory: lifecycle)
            defer { admission.finish() }
            isBusy = true
            applying = true
            defer { if request == token { applying = false } }
            let engine = document.engine
            try engine.setTerrainWritable(writable: !document.isLocked)
            guard !document.isLocked else { throw EngineError.Failed(message: "Unlock the document before applying the proposal.") }
            let variant = comparesVariants ? selectedVariant : nil
            let manual = manualTitle
            if let manual {
                guard manual.owner == lifecycle.incarnationId(), record.targets == ["art:" + manual.id] else {
                    throw EngineError.Failed(message: "Select the original title and compare again.")
                }
            }
            if manual != nil { document.pendingTitleOperation = id }
            defer { if manual != nil { document.pendingTitleOperation = nil } }
            let text = try await Task.detached {
                if let manual {
                    guard let variant else { throw EngineError.Failed(message: "Choose a title treatment.") }
                    return try engine.applyManualTitleVariant(admission: admission, operationId: id,
                        variant: variant, titleId: manual.id, revision: record.baseRevision)
                }
                return try engine.applyProposalVariant(admission: admission, operationId: id, variant: variant)
            }.value
            guard isCurrent(token, id) else { return }
            applying = false
            let outcome = Outcome.decode(text)
            if manual != nil, case .success = outcome {
                document.consumeNativeHistory()
                document.changed()
            } else {
                document.consumeNativeHistory()
                if case .success = outcome {
                    if let draftID = requestContext?.widthDraftID, document.state.parkedWidth?.id == draftID {
                        document.state.parkedWidth = nil
                    }
                    document.inspectorHistory.noteApplied(id, originalNames: originalNames)
                }
            }
            isBusy = false
            if outcome.tag != "success" && outcome.tag != "unchanged" {
                lastApplyFailure = Self.description(outcome)
                message = lastApplyFailure
            }
            refreshStatus()
            await task?.value
            if case .success(let revision, _, _) = outcome,
               isCurrent(token, id), hasAppliedCard, status?.currentRevision == revision,
               let run = requestContext?.runID {
                document.activeChat?.workflowApplied(id, run: run, revision: revision)
            }
        } catch {
            if isCurrent(token, id) {
                isBusy = false
                lastApplyFailure = error.localizedDescription
                message = lastApplyFailure
                refreshStatus()
            }
        }
    }
    /// Read the current engine pipeline and actual displayed quality together.
    /// The comparison images and completed jobs are not final-canvas receipts.
    func checkRelief() async {
        guard !isBusy, hasAppliedCard, let document, let record, record.steps.count == 1,
              let step = record.steps.first, step.operation == "terrain.pipeline.set",
              let layer = step.layerID, let expected = step.after?["pipeline"] else { return }
        let token = request, id = record.operationID, engine = document.engine
        guard isCurrent(token, id) else { invalidate(); return }
        do {
            let owned = try newControl(["terrain.pipeline.get", "terrain.render_status.get"])
            isBusy = true
            control = owned
            defer {
                owned.stop()
                if isCurrent(token, id) { isBusy = false; control = nil }
            }
            let read = try await Self.invoke(engine, owned, "terrain.pipeline.get", .object(["layer_id": .string(layer)]))
            let report = try await Self.invoke(engine, owned, "terrain.render_status.get", .object([:]))
            guard isCurrent(token, id) else { return }
            guard case .success(let revision, let pipeline, _) = read,
                  revision == UInt64(clamping: document.state.revision),
                  case .success(revision, let rows, _) = report, expected == pipeline else {
                message = "The current pipeline could not be matched to this treatment. Review Terrain."
                return
            }
            guard ReliefShading.ready(rows, layer: layer), !engine.lastFrameWasStale() else {
                message = "The new relief is not confirmed on the canvas. Wait for Final and check again."
                return
            }
            message = "Final relief matches the applied pipeline. Check river edges and town names at output size."
        } catch {
            if isCurrent(token, id) { message = "Relief could not be verified. Check the render in Terrain." }
        }
    }

    /// Read an earlier applied receipt into a separate sheet model. Never
    /// replace the document’s current candidate, its selection, or its run.
    func openEarlier(_ entry: MapHistoryEntry) async {
        guard let document, !isBusy, record == nil, let operation = entry.operationID,
              let names = entry.proposalTargets else { return }
        let engine = document.engine
        let lifecycle = engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.incarnationId() == entry.incarnation else {
            message = "The original document was replaced."
            return
        }
        let token = request
        isBusy = true
        defer { if request == token { isBusy = false; control = nil } }
        do {
            let owned = try engine.beginAgentRunScoped(documentId: lifecycle.documentId(),
                allowedOperationIds: ["agent.proposal.check"], refuseConstrainedMutations: false)
            control = owned
            defer { owned.stop() }
            let status = try Self.decodeStatus(await Self.invoke(engine, owned,
                "agent.proposal.check", .object(["operation_id": .string(operation)])))
            let current = engine.documentLifecycleControl()
            guard request == token, !Task.isCancelled, !current.isClosed(),
                  current.incarnationId() == entry.incarnation,
                  status.record.operationID == operation, status.record.state == "applied",
                  status.record.documentID == current.documentId() else {
                throw CancellationError()
            }
            incarnation = entry.incarnation
            originalNames = names
            adopt(status)
            isCardVisible = true
        } catch {
            if request == token {
                message = "The original receipt is unavailable. This entry can’t be reverted separately."
            }
        }
    }

    struct RevertReview: Equatable {
        let request: UUID
        let visibility: UUID
        let proposal: String
        let revision: UInt64
        let rowID: UInt32
    }

    func rowIsLocked(_ row: AgentProposalStatus.Row) -> Bool {
        if locked { return true }
        guard let document, let layer = row.layerID else { return false }
        return document.state.isLocked(layer)
    }

    func revertReview(rowID: UInt32) -> RevertReview? {
        guard isCardVisible, hasAppliedCard, !isBusy, !locked, let document, !document.isLocked,
              let record, let status, record.operationID == status.record.operationID,
              status.currentRevision == UInt64(clamping: document.state.revision),
              let row = status.rows.first(where: { $0.rowID == rowID }),
              row.revertState == "available", !rowIsLocked(row) else { return nil }
        return RevertReview(request: request, visibility: visibility, proposal: record.operationID,
                            revision: status.currentRevision, rowID: rowID)
    }

    func revert(rowID: UInt32) async {
        guard let review = revertReview(rowID: rowID) else { return }
        await revert(review: review)
    }

    func revert(review: RevertReview) async {
        let rowID = review.rowID
        guard revertReview(rowID: rowID) == review, let document, let record else { return }
        let token = request; let id = record.operationID
        guard isCurrent(token, id) else { invalidate(); return }
        lastApplyFailure = nil
        do {
            try document.flushPendingDocumentEdits()
            guard isCurrent(token, id) else { invalidate(); return }
            guard revertReview(rowID: rowID) == review,
                  document.engine.revision() == review.revision else {
                message = "The map changed. Review the current values first."
                refreshStatus()
                return
            }
            let admission = try document.beginNativeEngineEdit(expectedHistory: document.engine.documentLifecycleControl())
            defer { admission.finish() }
            guard !document.isLocked else { message = "Unlock the document to revert."; return }
            let engine = document.engine
            try engine.setTerrainWritable(writable: !document.isLocked)
            let spec: String
            if let retained = revertRequests[rowID] { spec = retained }
            else {
                let wire = ProposalRowRevertRequest(operationID: UUID().uuidString.lowercased(), proposalOperationID: id,
                    rowID: rowID, expectedRevision: review.revision)
                spec = String(decoding: try JSONEncoder().encode(wire), as: UTF8.self)
                revertRequests[rowID] = spec
            }
            isBusy = true
            let text = try await Task.detached { try engine.revertProposalRow(admission: admission, specJson: spec) }.value
            guard isCurrent(token, id) else { return }
            document.consumeNativeHistory(); isBusy = false
            let outcome = Outcome.decode(text)
            // A definite stale refusal committed no compensation. A later
            // explicit attempt needs a fresh key/current revision; preserve
            // the original key when delivery is uncertain or succeeded.
            if case .staleRevision = outcome { revertRequests[rowID] = nil }
            lastApplyFailure = outcome.tag == "success" ? nil : Self.description(outcome)
            message = lastApplyFailure
            refreshStatus()
            await task?.value
        } catch {
            if isCurrent(token, id) {
                isBusy = false
                lastApplyFailure = error.localizedDescription
                message = lastApplyFailure
                refreshStatus()
            }
        }
    }
    func discard() async {
        guard !isBusy, hasProposal, let document, let record else { return }
        let token = request; let id = record.operationID; let engine = document.engine
        guard isCurrent(token, id) else { invalidate(); return }
        isBusy = true
        do {
            let owned = try newControl(["agent.proposal.cancel"]); control = owned
            defer { owned.stop() }
            let outcome = try await Self.invoke(engine, owned, "agent.proposal.cancel", .object(["operation_id": .string(id)]))
            guard isCurrent(token, id) else { return }
            isBusy = false; control = nil
            if case .success = outcome {
                if let run = requestContext?.runID { document.activeChat?.workflowDeclined(id, run: run) }
                invalidate()
            } else { message = Self.description(outcome) }
        } catch { if isCurrent(token, id) { isBusy = false; message = error.localizedDescription } }
    }
    func reprepare(confirming confirmed: ProposalRefreshReview? = nil) async {
        guard !isBusy, hasProposal, let document, let context = requestContext else { message = "The original human request is unavailable. Discard and send a fresh request."; return }
        guard isCardVisible, !requiredTargetsMismatch, let original = record, let status else { message = "Review the original request and targets in Chat."; return }
        let revision = status.currentRevision
        guard status.record.operationID == original.operationID,
              revision == document.engine.revision(), !document.hasRegisteredDrafts else {
            message = "Finish manual edits and review the current map first."
            if !document.hasRegisteredDrafts { refreshStatus() }
            return
        }
        guard confirmed == nil || confirmed == refreshReview else { return }
        if let review = refreshReview, review.requiresDecision, confirmed != review { return }
        let token = request; let id = record?.operationID ?? ""
        guard isCurrent(token, id), context.documentID == record?.documentID, context.incarnation == incarnation,
              !context.humanRequest.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { invalidate(); return }
        var ids = Set(document.engine.listLayers().map(\.id))
        if record?.isLayout == true {
            ids = Set(LayoutPageSummary.decodeList(document.engine.pageList()).0.map { "setup:" + $0.id })
            if let items = try? document.engine.artList(pageId: nil) {
                ids.formUnion(LayoutArtItem.decodeList(items).map { "art:" + $0.id })
            }
        }
        guard !context.targetLayerIDs.isEmpty, Set(context.targetLayerIDs).count == context.targetLayerIDs.count,
              Set(context.targetLayerIDs).isSubset(of: ids) else {
            message = record?.isLayout == true ? "Original page objects are unavailable. Clarify the targets in Chat." : "Original target layers are deleted or ambiguous. Keep current and clarify the targets in Chat."; return
        }
        guard let replay = status.validity == "out_of_date" ? refreshReview?.replay : original.replay else {
            message = refreshReview?.summary ?? "Review the original request and targets in Chat."
            return
        }
        guard document.chatModel.canReprepareProposal else { message = "Finish or Stop the current Chat run before Re-prepare."; return }
        guard let retry = AgentChatModel.ReprepareRequest(context, revision: revision, replay: replay) else {
            message = CatalogFirmsReport.keyHint
            return
        }
        await discard() // This explicit button authorizes retiring the old candidate.
        guard record == nil, !document.engine.documentLifecycleControl().isClosed(),
              document.engine.documentLifecycleControl().documentId() == context.documentID,
              document.engine.documentLifecycleControl().incarnationId() == context.incarnation else { return }
        guard document.engine.revision() == revision, !document.hasRegisteredDrafts else {
            document.chatModel.reportReprepareChange()
            return
        }
        document.chatModel.reprepareProposal(retry)
    }
    private static func description(_ outcome: Outcome) -> String {
        switch outcome {
        case .staleRevision: "The map changed. Review its current status and Re-prepare if affected."
        case .denied(let code, _, let diagnostic): diagnostic ?? code
        case .failed(let message): message
        case .validationError(let errors): errors.map(\.message).joined(separator: "; ")
        case .cancelled: "Preview stopped. The retained proposal is unapplied; retry or explicitly Discard."
        default: "Preview unavailable. Keep current, Re-prepare, or explicitly Discard."
        }
    }
}

struct AgentProposalDisplayChange: Identifiable {
    let id: String
    let label: String
    let before: String
    let after: String
}
extension AgentProposalRecord {
    static func layoutLabel(_ path: String, names: [String: String]) -> String? {
        let parts = path.split(separator: "/")
        guard parts.count >= 4, parts[0] == "pages" else { return nil }
        if parts[1] == "art", let name = names[String(parts[2])], !name.isEmpty {
            if path.hasSuffix("/font/size_pt") { return name + " · Type size" }
            if path.hasSuffix("/fill") { return name + " · Ink" }
        }
        let object = parts[1] == "art" ? "Artwork" : "Page"
        let field = parts.dropFirst(3).joined(separator: " · ").replacingOccurrences(of: "_", with: " ").capitalized
        return "\(object) \(parts[2].prefix(8)) · \(field)"
    }

    /// Presentation of actual JSON differences; no proposed values are inferred.
    var displayChanges: [AgentProposalDisplayChange] { displayChanges(variant: "A") }
    func displayChanges(variant: String) -> [AgentProposalDisplayChange] {
        Self.differences(in: displayedSteps(variant))
    }
    static func differences(in steps: [Step], names: [String: String] = [:]) -> [AgentProposalDisplayChange] {
        var rows: [AgentProposalDisplayChange] = []
        var omitted = 0
        func walk(_ before: JSONValue, _ after: JSONValue, path: String, depth: Int) {
            guard before != after else { return }
            if depth < 12, case .object(let a) = before, case .object(let b) = after {
                for key in Set(a.keys).union(b.keys).sorted() {
                    walk(a[key] ?? .null, b[key] ?? .null, path: path + "/" + key, depth: depth + 1)
                }
            } else if depth < 12, case .array(let a) = before, case .array(let b) = after, a.count == b.count {
                for index in a.indices { walk(a[index], b[index], path: path + "/\(index + 1)", depth: depth + 1) }
            } else {
                guard rows.count < 64 else { omitted += 1; return }
                let strokeWidth = path.hasPrefix("/style/rules/") && path.contains("/symbol/layers/") &&
                    (path.hasSuffix("/width") || path.hasSuffix("/width/constant") || path.hasSuffix("/width/constant/value"))
                func value(_ v: JSONValue) -> String {
                    if (strokeWidth || path.hasSuffix("_pt")) && v.doubleValue != nil { return v.jsonText + " pt" }
                    if path == "/opacity", let opacity = v.doubleValue {
                        if let exact = Decimal(string: v.jsonText, locale: Locale(identifier: "en_US_POSIX")),
                           exact != 0 || opacity == 0 {
                            return (exact * 100).formatted(.number.precision(.significantDigits(1...17))) + "%"
                        }
                        return v.jsonText
                    }
                    return v.stringValue ?? v.jsonText
                }
                let label = path.split(separator: "/").filter { !["constant", "value"].contains(String($0)) }
                    .joined(separator: " · ").replacingOccurrences(of: "_", with: " ").capitalized
                rows.append(.init(id: "\(rows.count):\(path)", label: strokeWidth ? "Stroke width" : Self.layoutLabel(path, names: names) ?? label, before: value(before), after: value(after)))
            }
        }
        for step in steps {
            let removedLabel = step.operation == "label.override.remove"
            let clearedFill = step.operation == "art.node.set" && step.path.hasSuffix("/fill")
            if step.after == nil, removedLabel || clearedFill, step.before != .null {
                guard rows.count < 64 else { omitted += 1; continue }
                rows.append(.init(id: "\(rows.count):\(step.path)", label: removedLabel
                    ? "Label override · Feature \(step.path.split(separator: "/").last ?? "unknown")"
                    : Self.layoutLabel(step.path, names: names) ?? "Fill",
                    before: step.before.stringValue ?? step.before.jsonText, after: "Removed"))
            } else {
                walk(step.before, step.after ?? step.before, path: step.path, depth: 0)
            }
        }
        if omitted > 0 {
            rows.append(.init(id: "more", label: "Change detail", before: "64 values shown",
                              after: "\(omitted) omitted"))
        }
        if rows.isEmpty { rows.append(.init(id: "unchanged", label: "Map values", before: "Current", after: "Unchanged")) }
        return rows
    }
}
