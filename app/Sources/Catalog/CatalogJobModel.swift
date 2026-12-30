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
    @ObservationIgnored private var ended: Set<String> = []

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
        let source: NetworkJobPresentation.Source = plan.providerId == "osm-local" ? .localFiles
            : (plan.usesBundledSolent ? .bundled : .network)
        launches[id] = Launch(operation: NetworkJobPresentation.operationID, source: source,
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
        if record.operationId == NetworkJobPresentation.operationID,
           record.id == last?.id, receipt?.snapshot.providerId == "osm-local" { return .localFiles }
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
        ended.removeAll()
        launches.removeAll()
        receipt = nil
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
                    operations: Set<String> = [NetworkJobPresentation.operationID]) -> JobRecord? {
        guard let record = live ?? last, let operation = record.operationId,
              operations.contains(operation) else { return nil }
        if operation == NetworkJobPresentation.operationID, record.state == .completed {
            guard let datasetId, receipt?.snapshot.datasetId == datasetId else { return nil }
        }
        return record
    }

    /// A successful Add advances the revision, so the current plan will
    /// already be different. Read actual storage only for the completed job.
    func completedTransfer(_ job: JobRecord) async -> CatalogTransferStatus? {
        guard let document, job.state == .completed, last?.id == job.id, let receipt else { return nil }
        let engine = document.engine
        let id = receipt.snapshot.planId
        let status = await Task.detached(priority: .utility) {
            try? CatalogJSON.decode(CatalogTransferStatus.self, from: engine.catalogTransferStatus(planId: id))
        }.value
        guard last?.id == job.id, let status,
              status.verifiedDelivery(plan: id, job: job.id, role: receipt.snapshot.datasetId,
                                      revision: engine.revision(), acceptedJobs: []) != nil,
              !Task.isCancelled else { return nil }
        return status
    }

    /// Stop the displayed job through its Studio owner, which also records
    /// a late Stop when publication wins the race.
    func cancel(id: String) {
        guard let document, let live, live.id == id, !live.cancelRequested,
              live.state == .queued || live.state == .running,
              let job = document.studioActivity.active.first(where: { $0.id == id }) else { return }
        document.studioActivity.stop(job)
    }

    /// Apply `record`. An event (`sequence` set) older than one already
    /// applied for the job is dropped; a listed record (`sequence` nil)
    /// applies only to a job no event has reported yet. Nothing moves a job
    /// back from a terminal state.
    func observe(_ record: JobRecord, sequence: UInt64? = nil) {
        guard let operation = record.operationId, NetworkJobPresentation.operationIDs.contains(operation),
              !ended.contains(record.id) else { return }
        if let sequence {
            if let seen = sequences[record.id], seen >= sequence { return }
            sequences[record.id] = sequence
        } else if sequences[record.id] != nil {
            return
        }
        switch record.state {
        case .queued, .running, .cancelling:
            live = record
        case .completed, .failed, .cancelled, .unknownEffect:
            ended.insert(record.id)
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
