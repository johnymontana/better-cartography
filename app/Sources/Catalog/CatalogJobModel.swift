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
        if last?.id != id { launches[id] = nil }
        guard let old = transfers.removeValue(forKey: id) else { return }
        if latest[old.plan.datasetId] == id { latest[old.plan.datasetId] = nil }
    }
    /// The last one that ended.
    private(set) var last: JobRecord?
    // Read just the identity once, even for a large asset inventory.
    private struct Receipt: Decodable {
        struct Source: Decodable {
            let datasetId, planId: String
            let providerId: String?
        }
        let snapshot: Source
    }
    private var receipt: Receipt?
    @ObservationIgnored private weak var document: MapDocument?
    /// The newest event sequence applied per job id. Events reach the main
    /// actor through separate tasks, which need not run in order.
    @ObservationIgnored private var sequences: [String: UInt64] = [:]
    /// Jobs seen in a terminal state; a terminal state is final.
    private(set) var terminalStates: [String: JobState] = [:]

    init(document: MapDocument) {
        self.document = document
    }

    // Bind the source and checklist to the job launched from this plan.
    // Changing selection must not turn an offline import into a download.
    private struct Launch {
        let operation: String
        let source: NetworkJobPresentation.Source
        let stages: [String]
    }
    private var launches: [String: Launch] = [:]

    func rememberLaunch(_ id: String, plan: CatalogAcquisitionPlan) {
        launches[id] = Launch(operation: NetworkJobPresentation.operationID, source: plan.transferSource,
                              stages: plan.stages.map(\.rawValue))
    }

    func rememberRecipeLaunch(_ id: String, plan: CatalogRecipePlan) {
        // Match the engine's runnable roles. A missing or omitted download
        // cannot turn a group of saved layers into a network transfer.
        let saved = plan.roles.contains { $0.local != nil }
        let downloads = plan.roles.contains { $0.missing == nil && $0.plan != nil }
        launches[id] = Launch(operation: NetworkJobPresentation.recipeOperationID,
                              source: saved && !downloads ? .savedLayers : .network,
                              stages: plan.stages)
    }

    private func launch(for record: JobRecord) -> Launch? {
        guard let launch = launches[record.id], launch.operation == record.operationId else { return nil }
        return launch
    }

    func source(for record: JobRecord) -> NetworkJobPresentation.Source {
        if record.operationId == NetworkJobPresentation.operationID {
            if record.id == last?.id, receipt?.snapshot.providerId == "osm-local" { return .localFiles }
            if let transfer = transfers[record.id] { return transfer.plan.transferSource }
        }
        return launch(for: record)?.source ?? .network
    }

    func presentation(for record: JobRecord, stages: [String]) -> NetworkJobPresentation? {
        NetworkJobPresentation(record: record, stages: launch(for: record)?.stages ?? stages, source: source(for: record))
    }

    /// Activity owns the single document registration and updates the
    /// catalog projection from that same journal-free snapshot.
    func attach() { document?.studioActivity.attach() }

    func detach() {
        sequences.removeAll()
        launches.removeAll()
        receipt = nil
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

    /// Add changes the plan revision. Match a successful receipt to the
    /// dataset instead, keeping Stop and failures available across selections.
    func cardRecord(for datasetId: String?,
                    operations: Set<String> = [NetworkJobPresentation.operationID],
                    transferRecord: JobRecord? = nil) -> JobRecord? {
        // A Studio card follows its own transfer even after another job
        // finishes. Never let a stale card fall through to an unrelated job.
        if let transferRecord {
            guard let transfer = transfers[transferRecord.id], transfer.plan.datasetId == datasetId,
                  let record = transfer.record, record.operationId == NetworkJobPresentation.operationID,
                  operations.contains(NetworkJobPresentation.operationID),
                  record.state != .completed || transfer.layerID != nil else { return nil }
            return record
        }
        guard let record = live ?? last, let operation = record.operationId,
              operations.contains(operation) else { return nil }
        if operation == NetworkJobPresentation.operationID, record.state == .completed {
            guard let datasetId, receipt?.snapshot.datasetId == datasetId else { return nil }
        }
        return record
    }

    private func completedSource(_ job: JobRecord) -> Receipt.Source? {
        guard job.operationId == NetworkJobPresentation.operationID, job.state == .completed else { return nil }
        if let transfer = transfers[job.id] {
            // StudioTransfer.accept verified both the plan and dataset in the receipt.
            guard transfer.record?.state == .completed, transfer.layerID != nil else { return nil }
            let plan = transfer.plan
            return Receipt.Source(datasetId: plan.datasetId, planId: plan.planId, providerId: plan.providerId)
        }
        return last?.id == job.id ? receipt?.snapshot : nil
    }

    /// A successful Add advances the revision, so the current plan will
    /// already be different. Read actual storage only for the completed job.
    func completedTransfer(_ job: JobRecord) async -> CatalogTransferStatus? {
        guard let document, let source = completedSource(job) else { return nil }
        let engine = document.engine
        let id = source.planId
        let status = await Task.detached(priority: .utility) {
            try? CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: id))
        }.value
        guard let current = completedSource(job), current.planId == id, current.datasetId == source.datasetId,
              let status, status.verifiedDelivery(plan: id, job: job.id, role: source.datasetId,
                                      revision: engine.revision(), acceptedJobs: []) != nil,
              !Task.isCancelled else { return nil }
        return status
    }

    /// Stop the displayed job through its Studio owner, which also records
    /// a late Stop when publication wins the race.
    func cancel(id: String) {
        guard let activity = document?.studioActivity,
              let job = activity.active.first(where: { $0.id == id && $0.canStop }),
              let operation = job.operation, NetworkJobPresentation.operationIDs.contains(operation) else { return }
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
            if let previous = last?.id { launches[previous] = nil }
            receipt = nil
            if operation == NetworkJobPresentation.operationID, record.state == .completed, let json = record.resultJson {
                receipt = try? CatalogJSON.decode(Receipt.self, from: json)
            }
            last = record
            if let document { document.activeChat?.workflowJob(record, document: document) }
        }
    }
}
