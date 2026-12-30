// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The document's catalog acquisition jobs (#336), for the toolbar pill and
/// the job card. It keeps the engine's records as they arrive; Cancel goes
/// to the engine's registry. No acquisition logic lives here.
@MainActor @Observable
final class CatalogJobModel {
    /// The running acquisition, if any.
    private(set) var live: JobRecord?
    private(set) var transfers: [String: StudioTransfer] = [:]
    private var latest: [String: String] = [:]

    // These guards outlive the recent-activity display limit. Keep the
    // plan keyed to a verified engine layer ID so Undo permits re-adding
    // and Redo protects the restored copy.
    private var delivered: [String: CatalogAcquisitionPlan] = [:]
    private var unresolved = Set<String>()

    func remember(id: String, offer: StudioTransferOffer) {
        guard transfers[id] == nil else { return }
        transfers[id] = StudioTransfer(id: id, offer: offer)
        latest[offer.plan.datasetId] = id
    }

    func notice(for plan: CatalogAcquisitionPlan) -> String? {
        if unresolved.contains(plan.datasetId) {
            return "Unknown transfer outcome. Check the map and Activity before trying again."
        }
        if let message = transfer(for: plan.datasetId)?.notice(for: plan) { return message }
        if let document, document.state.layers.contains(where: { layer in
            guard let previous = delivered[layer.id] else { return false }
            return StudioTransfer.sameCopy(previous, plan)
        }) { return "This copy is already in the map. Inspect its source in Data." }
        return nil
    }

    func transfer(for dataset: String?) -> StudioTransfer? {
        guard let dataset, let id = latest[dataset] else { return nil }
        return transfers[id]
    }

    func forget(_ id: String) {
        guard let old = transfers.removeValue(forKey: id) else { return }
        if latest[old.plan.datasetId] == id { latest[old.plan.datasetId] = nil }
    }
    /// The last one that ended.
    private(set) var last: JobRecord?
    @ObservationIgnored private weak var document: MapDocument?
    /// The newest event sequence applied per job id. Events reach the main
    /// actor through separate tasks, which need not run in order.
    @ObservationIgnored private var sequences: [String: UInt64] = [:]
    /// Jobs seen in a terminal state; a terminal state is final.
    private(set) var terminalStates: [String: JobState] = [:]

    init(document: MapDocument) {
        self.document = document
    }

    /// Activity owns the single document registration and updates the
    /// catalog projection from that same journal-free snapshot.
    func attach() { document?.studioActivity.attach() }

    func detach() {
        sequences.removeAll()
        terminalStates.removeAll()
        transfers.removeAll()
        latest.removeAll()
        delivered.removeAll()
        unresolved.removeAll()
        live = nil
        last = nil
    }

    /// Keep the slots distinct. On the first Stop the same job ID moves
    /// from live to last, and the action bar needs a fresh offline status.
    struct TransferKey: Equatable, Sendable {
        let planId: String?
        let live: String?
        let last: String?
    }

    func transferKey(for planId: String?) -> TransferKey {
        TransferKey(planId: planId, live: live?.id, last: last?.id)
    }

    /// A successful Add advances the revision, so the current plan will
    /// already be different. Read actual storage only for the completed job.
    func completedTransfer(_ job: JobRecord) async -> CatalogTransferStatus? {
        struct Result: Decodable { var snapshot: CatalogSourceSnapshot }
        guard let document, job.state == .completed, let json = job.resultJson,
              let result = try? CatalogJSON.decode(Result.self, from: json) else { return nil }
        let engine = document.engine
        let id = result.snapshot.planId
        let status = await Task.detached(priority: .utility) {
            try? CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: id))
        }.value
        guard let status,
              status.verifiedDelivery(plan: id, job: job.id, role: result.snapshot.datasetId,
                                      revision: engine.revision(), acceptedJobs: []) != nil,
              !Task.isCancelled else { return nil }
        return status
    }

    /// Cancel the running acquisition through the engine's registry.
    func cancel(id: String) {
        guard let activity = document?.studioActivity,
              let job = activity.active.first(where: { $0.id == id && $0.network }) else { return }
        activity.stop(job)
    }

    /// Apply `record`. An event (`sequence` set) older than one already
    /// applied for the job is dropped; a listed record (`sequence` nil)
    /// applies only to a job no event has reported yet. Nothing moves a job
    /// back from a terminal state.
    func observe(_ record: JobRecord, sequence: UInt64? = nil) {
        guard let operation = record.operationId, NetworkJobPresentation.operationIDs.contains(operation),
              terminalStates[record.id] == nil else { return }
        if let sequence {
            if let seen = sequences[record.id], seen >= sequence { return }
            sequences[record.id] = sequence
        } else if sequences[record.id] != nil {
            return
        }
        transfers[record.id]?.accept(record)
        if let transfer = transfers[record.id] {
            if let layer = transfer.layerID, transfer.complete { delivered[layer] = transfer.plan }
            if record.state == .unknownEffect { unresolved.insert(transfer.plan.datasetId) }
        }
        switch record.state {
        case .queued, .running, .cancelling:
            live = record
        case .completed, .failed, .cancelled, .unknownEffect:
            terminalStates[record.id] = record.state
            sequences[record.id] = nil
            if live?.id == record.id || live == nil { live = nil }
            last = record
            if let document { document.activeChat?.workflowJob(record, document: document) }
        }
    }
}
