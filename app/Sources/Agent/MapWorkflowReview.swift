// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

/// The host owns the joins between ordinary runs. Keep only identities and
/// decisions here. No model text, preview pixels, approval or destination.
struct MapWorkflowReview: Sendable, Equatable, Identifiable, Codable {
    enum Phase: String, Sendable, Codable {
        case suggested, adding, dataReady, designing, waitingForApply, applied
        case reviewed, exporting, exported, blocked, cancelled, currentDesign, coverage
    }
    struct Candidate: Sendable, Equatable, Codable {
        let planID: String
        let datasetID: String
    }

    private(set) var id = UUID()
    private(set) var origin: MapWorkflowPlan.Origin
    private(set) var revision: UInt64
    private(set) var phase: Phase
    private(set) var layers: [String] = []
    private(set) var runID: UUID?
    private(set) var catalogProposalID: String?
    private(set) var data: WorkflowData?
    private(set) var candidates: [Candidate] = []
    private(set) var planID: String?
    private(set) var acquisitionJobID: String?
    private(set) var acquisitionRoleID: String?
    private(set) var acquisitionTransfer: CatalogTransferPlan?
    private(set) var acquisitionSnapshotID: String?
    private(set) var designProposalID: String?
    private(set) var exportJobID: String?
    private(set) var reason: String?
    private(set) var title = ""
    private(set) var stopped = false
    private(set) var needsCheck = false
    private(set) var exportKey: OperationKey?
    private(set) var publicationUnknown = false

    /// A real succeeded operation may stop at native review even if the SDK's
    /// representation was too large. Never treat that as model observation.
    @MainActor
    init?(summary: AgentRunSummary, runID: UUID, documentID: String, incarnation: UUID, conversationID: UUID,
          data: WorkflowData? = nil) {
        guard let event = summary.userEventID, event > 0, summary.stage == .completed,
              !summary.hasInFlightEffect else { return nil }
        origin = .init(documentID: documentID, incarnation: incarnation, conversationID: conversationID,
                       originalEventID: event, revision: summary.finalRevision)
        revision = summary.finalRevision
        self.runID = runID
        let answers = summary.toolCompletions.filter { $0.key.runID == runID }
        if let suggestion = summary.catalogPlan,
           let result = answers.compactMap({ CatalogPlanProposal.decode($0) }).last,
           result.revision == revision, result.proposal.proposalId == suggestion.proposalID {
            if let data {
                guard revision == data.revision, data.covers(result.proposal.area) else { return nil }
                self.data = data
                layers = data.bindings.map(\.layerID)
            }
            catalogProposalID = suggestion.proposalID
            candidates = result.proposal.candidates.filter(\.acquirable).map {
                Candidate(planID: $0.planId, datasetID: $0.datasetId)
            }
            phase = .suggested
            if let data { checkRoles(data) }
            else if candidates.isEmpty { block("No suggested plan can be added. Check the blockers in Catalog.") }
        } else if let record = Self.proposal(summary, runID: runID, documentID: documentID) {
            layers = record.targets.sorted()
            designProposalID = record.operationID
            phase = .waitingForApply
        } else { return nil }
    }

    /// Only offer a guided PNG when all prerequisites are proven reusable.
    /// Page creation, manual choices and missing sources stay in the brief.
    init?(plan: MapWorkflowPlan) {
        guard plan.stop == nil, plan.target == .rasterMap,
              plan.steps.filter({ $0.mode != .reuse }).map(\.id) == [.design, .proof, .rasterMap],
              !plan.steps.contains(where: { $0.mode == .manual }),
              case .layers(let ids)? = plan.steps.first(where: { $0.id == .map })?.binding,
              !ids.isEmpty, ids.count <= 8 else { return nil }
        origin = plan.origin
        revision = origin.revision
        layers = ids
        phase = .dataReady
    }

    private static func proposal(_ summary: AgentRunSummary, runID: UUID, documentID: String) -> AgentProposalRecord? {
        guard let staged = summary.stagedProposal, staged.baseRevision == summary.finalRevision,
              let answer = summary.toolCompletions.last(where: {
                  $0.key.runID == runID && $0.operationID == "agent.proposal.begin"
              }), let record = AgentStagedProposal.decode(answer), record.documentID == documentID,
              record.state == "previewing", record.operationID == staged.operationID, !record.isLayout,
              record.baseRevision == staged.baseRevision, !record.targets.isEmpty else { return nil }
        return record
    }

    mutating func block(_ message: String) {
        guard ![.blocked, .cancelled, .exported].contains(phase) else { return }
        phase = .blocked
        reason = message
    }

    mutating func cancel() {
        guard ![.blocked, .cancelled, .exported].contains(phase) else { return }
        phase = .cancelled
    }

    private mutating func checkRoles(_ data: WorkflowData) {
        layers = data.bindings.map(\.layerID)
        if data.missing.isEmpty {
            phase = .dataReady
        } else if candidates.contains(where: { data.needs($0.datasetID) }) {
            phase = .suggested
        } else {
            block("No eligible suggestion for the remaining inputs. Check coverage and blockers or request another source.")
        }
    }

    mutating func added(proposalID: String, plan: CatalogAcquisitionPlan, jobID: String) {
        guard phase == .suggested, !stopped, proposalID == catalogProposalID, !jobID.isEmpty,
              plan.acquirable, plan.blockers.isEmpty, plan.area.frozenAtRevision == revision else { return }
        let candidate = Candidate(planID: plan.planId, datasetID: plan.datasetId)
        if let data {
            guard data.needs(plan.datasetId), data.covers(plan.area) else { return }
        }
        if !candidates.contains(candidate) {
            guard let index = candidates.firstIndex(where: { $0.datasetID == plan.datasetId }) else { return }
            // After an earlier Add, a freshly reviewed plan for the same
            // missing source and area can replace the previous revision's ID.
            if let data, data.bindings.contains(where: { $0.jobID != nil }) {
                candidates[index] = candidate
            } else {
                // A changed terrain budget alone is a separate Catalog Add.
                if plan.transfer?.maxDownloadBytes != nil, CatalogTerrainOptions.includes(plan.datasetId) {
                    block("The terrain plan changed. Check the Add job in Catalog. Once the layer is ready, ask for a new design.")
                }
                return
            }
        }
        planID = plan.planId
        acquisitionSnapshotID = nil
        acquisitionJobID = jobID
        acquisitionRoleID = plan.datasetId
        acquisitionTransfer = plan.transfer
        phase = .adding
    }

    /// The exact Add job must both succeed and resolve to the same live layer
    /// source. This also rejects a replay after Undo removed that layer.
    mutating func acquired(_ job: JobRecord, engine: Engine) {
        guard phase == .adding, job.id == acquisitionJobID, job.operationId == "catalog.acquisition.run",
              let planID else { return }
        switch job.state {
        case .queued, .running, .cancelling: return
        case .cancelled: cancel()
        case .unknownEffect, .failed: block("The Add job did not confirm a layer. Check Catalog before continuing.")
        case .completed:
            struct AddResult: Decodable {
                let layerId: String
                let snapshot: CatalogSourceSnapshot
            }
            let current = engine.revision()
            // Only .adding can accept the one bound job. Moving to .dataReady
            // consumes it, including a second callback from jobRecord.
            guard job.kind == .import, let role = acquisitionRoleID,
                  let json = job.resultJson, let result = try? CatalogJSON.decode(AddResult.self, from: json),
                  result.snapshot.planId == planID, result.snapshot.datasetId == role,
                  result.snapshot.completeness == .complete,
                  result.snapshot.requestedArea.frozenAtRevision == revision,
                  let text = try? engine.catalogTransferStatus(planId: planID),
                  let status = try? CatalogJSON.decode(CatalogTransferStatus.self, from: text),
                  let receipt = status.verifiedDelivery(plan: planID, job: job.id, role: role,
                                                        revision: current, acceptedJobs: [],
                                                        reviewedTransfer: acquisitionTransfer),
                  receipt.layerId == result.layerId, receipt.providerId == result.snapshot.providerId,
                  let source = try? engine.layerSource(layerId: receipt.layerId),
                  let report = try? CatalogJSON.decode(CatalogLayerSourceReport.self, from: source),
                  report.layerId == receipt.layerId, report.snapshot == result.snapshot,
                  engine.listLayers().contains(where: { $0.id == receipt.layerId }), engine.revision() == current else {
                block("The new layer could not be verified against the reviewed Catalog plan.")
                return
            }
            acquisitionSnapshotID = receipt.snapshotId
            revision = current
            if var data {
                if let problem = data.receive(report, jobID: job.id, engine: engine) { block(problem); return }
                guard engine.revision() == current else { block("The map changed while checking the source."); return }
                self.data = data
                checkRoles(data)
            } else {
                layers = [receipt.layerId]
                phase = .dataReady
            }
        }
    }

    mutating func begin(_ step: WorkflowRunStep) {
        switch (phase, step) {
        case (.dataReady, .design): phase = .designing
        case (.reviewed, .png):
            exportKey = nil
            exportJobID = nil
            phase = .exporting
        default: return
        }
        runID = nil
    }

    mutating func bind(run: UUID) {
        guard runID == nil, phase == .designing || phase == .exporting else { return }
        runID = run
    }

    mutating func ended(_ summary: AgentRunSummary, run: UUID, step: WorkflowRunStep, approved: OperationKey?) {
        guard runID == run, phase == .designing || phase == .exporting else { return }
        if summary.stage == .cancelled { cancel(); return }
        guard summary.stage == .completed, summary.finalRevision == revision, !summary.hasInFlightEffect else {
            block("The step did not finish at the reviewed revision. Check the map and History.")
            return
        }
        switch step {
        case .design:
            guard phase == .designing, let record = Self.proposal(summary, runID: run, documentID: origin.documentID),
                  record.targets == Set(layers) else {
                block("No matching design was staged. Review the layers and start a fresh request.")
                return
            }
            designProposalID = record.operationID
            phase = .waitingForApply
        case .mapImage: return // Standalone export has its own receipt, outside this plan.
        case .png(_, let path):
            // An export is inline. Its real receipt includes the final registry
            // record, even if the job event relay has not caught up yet.
            guard phase == .exporting, let approved, approved.runID == run,
                  let call = summary.toolCompletions.last(where: { $0.key == approved }),
                  call.operationID == "export.raster.run", call.expectedRevision == revision,
                  call.arguments["path"] == .string(path), call.arguments["format"] == .string("png"),
                  case .success(let actual, let payload, _) = call.outcome, actual == revision,
                  payload["commit_state"] == .string("committed"), payload["files"] == .array([.string(path)]),
                  let job = payload["job"], let jobID = job["id"]?.stringValue,
                  payload["job_id"] == .string(jobID), job["operation_id"] == .string(call.operationID),
                  job["idempotency_key"] == .string(approved.description), job["state"] == .string("completed") else {
                block("No matching approved export was confirmed. Check History and the destination before retrying.")
                return
            }
            exportJobID = jobID
            phase = .exported
        }
    }

    mutating func applied(proposalID: String, run: UUID, updatedRevision: UInt64) {
        guard phase == .waitingForApply, proposalID == designProposalID, run == runID,
              updatedRevision > revision else { return }
        revision = updatedRevision
        phase = .applied
    }

    mutating func reviewed() {
        if phase == .applied { phase = .reviewed }
    }
}

extension MapWorkflowReview {
    /// The title is a planning correction. It never edits native page art,
    /// retries a download or approves a write.
    mutating func changeTitle(_ title: String) {
        guard [.dataReady, .applied, .reviewed, .waitingForApply, .currentDesign].contains(phase),
              self.title != title, title.count <= 120 else { return }
        self.title = title
        if phase == .reviewed { phase = .applied }
        needsCheck = true
        reason = "Check the title in Layout and review fit, labels and credits again."
    }

    mutating func requestStop() {
        stopped = true
        if phase == .designing { phase = .cancelled }
    }

    mutating func trackExport(_ call: AgentToolCompletion) {
        guard phase == .exporting, call.operationID == "export.raster.run",
              call.key.runID == runID, case .needsApproval = call.outcome else { return }
        exportKey = call.key
    }

    mutating func observeExport(_ job: JobRecord) {
        guard phase == .exporting, job.operationId == "export.raster.run", let exportKey,
              job.idempotencyKey == exportKey.description, exportKey.runID == runID,
              exportJobID == nil || exportJobID == job.id else { return }
        exportJobID = job.id
        if stopped { settleExport(job) }
    }

    /// Terminal evidence wins even when Stop raced publication. A historical
    /// job is proof of the write, never proof that the file still exists.
    mutating func settleExport(_ job: JobRecord?) {
        guard phase == .exporting else { return }
        guard let job, job.id == exportJobID, job.operationId == "export.raster.run",
              let exportKey, job.idempotencyKey == exportKey.description else {
            unknownExport()
            return
        }
        switch job.state {
        case .completed where job.outputs.contains(where: \.published):
            phase = .exported
            reason = "The export finished before Stop took effect. Check its destination."
        case .failed, .cancelled:
            guard !job.outputs.contains(where: \.published), job.recoveryDirectory == nil else {
                unknownExport()
                return
            }
            phase = .cancelled
        case .queued, .running, .cancelling: break
        default: unknownExport()
        }
    }

    mutating func settledBeforeReopen(_ effect: EffectRecord?) {
        guard let effect, effect.key == exportKey, effect.runID == runID,
              effect.capabilityID == "export.raster.run", effect.status == .committed,
              let jobID = effect.jobID, exportJobID == nil || jobID == exportJobID,
              !effect.flags.contains(EffectFlag.requiresInspection), !effect.flags.contains(EffectFlag.imported) else {
            unknownExport()
            return
        }
        exportJobID = jobID
        phase = .exported
        reason = "History confirms the prior export. Check the destination."
    }

    mutating func unknownExport() {
        publicationUnknown = true
        block("The file outcome is unknown. Check the destination and History. No write will be repeated.")
    }

    mutating func keepCurrentDesign() {
        guard phase == .currentDesign else { return }
        phase = .applied
        designProposalID = nil
        reason = "Keeping the current design. Review fit, labels and credits before exporting."
    }

    /// Rebind only after an explicit user action and a fresh read. Changing
    /// the view invalidates coverage. Artwork or label edits invalidate the
    /// proof, not a matching source. Never revive an old engine proposal.
    mutating func revalidate(previous: WorkflowInputs?, current: WorkflowInputs, incarnation: UUID,
                             hasLiveProposal: Bool) {
        guard !publicationUnknown, phase != .exported else { return }
        guard current.documentID == origin.documentID, current.revision >= revision else {
            block("The saved map does not contain this workflow revision. Inspect the current map.")
            return
        }
        guard let previous, current.sources == previous.sources, !layers.isEmpty else {
            block("The source layer changed or was removed. Check its coverage before requesting a new plan.")
            return
        }
        let sameInstance = origin.incarnation == incarnation
        origin = .init(documentID: current.documentID, incarnation: incarnation,
                       conversationID: origin.conversationID, originalEventID: origin.originalEventID,
                       revision: origin.revision)
        revision = current.revision
        stopped = false
        needsCheck = false
        guard previous.area == current.area else {
            phase = .coverage
            reason = "The area changed. Check the source coverage for the new view and request a fresh plan."
            return
        }
        if let data, !data.missing.isEmpty {
            if !sameInstance || phase != .suggested {
                block("Some inputs are still missing. Request data again to recheck the available layers.")
            }
            return
        }
        switch phase {
        case .waitingForApply where sameInstance && hasLiveProposal && previous.design == current.design:
            reason = "Recheck the current comparison before applying."
        case .applied where previous.design == current.design, .reviewed where previous.design == current.design:
            phase = .applied
            reason = "Source layers verified. Check the title, fit, labels and credits again."
        case .applied, .reviewed, .currentDesign, .waitingForApply:
            phase = .currentDesign
            reason = "The previous comparison no longer applies. Inspect the current map, including any manual edits."
        case .cancelled where exportKey != nil:
            phase = previous.design == current.design ? .applied : .currentDesign
            reason = "The previous export was cancelled. Review the current design and choose a new destination."
        case .designing, .cancelled, .dataReady:
            phase = designProposalID == nil ? .dataReady : .applied
            reason = "Verified the existing layers. No new download is needed."
        default: break
        }
    }
}
