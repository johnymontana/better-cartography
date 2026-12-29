// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation
import Synchronization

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
    @ObservationIgnored private var subscription: UUID?
    @ObservationIgnored private var relay: Relay?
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
    private var launch: (id: String, source: NetworkJobPresentation.Source, stages: [String])?

    func rememberLaunch(_ id: String, plan: CatalogAcquisitionPlan) {
        let source: NetworkJobPresentation.Source = plan.providerId == "osm-local" ? .localFiles
            : (plan.usesBundledSolent ? .bundled : .network)
        launch = (id, source, plan.stages.map(\.rawValue))
    }

    func presentation(for record: JobRecord, stages: [String]) -> NetworkJobPresentation? {
        let acquisition = record.operationId == NetworkJobPresentation.operationID
        let current = acquisition && record.id == launch?.id ? launch : nil
        let restored = acquisition && record.id == last?.id && receipt?.snapshot.providerId == "osm-local"
        return NetworkJobPresentation(record: record, stages: current?.stages ?? stages,
                                      source: restored ? .localFiles : (current?.source ?? .network))
    }

    /// Follow the engine's job events, then read its current jobs, so a job
    /// that ends between the two is still seen. Called by the pill and the
    /// card when they appear; idempotent.
    func attach() {
        guard let document, subscription == nil, let bridge = document.agentJobBridge else { return }
        let relay = Relay { [weak self] sequence, record in
            Task { @MainActor in self?.observe(record, sequence: sequence) }
        }
        self.relay = relay
        subscription = bridge.add(observer: relay)
        for record in document.engine.jobList() { observe(record) }
    }

    func detach() {
        if let subscription { document?.agentJobBridge?.removeObserver(subscription) }
        subscription = nil
        relay = nil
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
        guard let status,
              status.verifiedDelivery(plan: id, job: job.id, role: receipt.snapshot.datasetId,
                                      revision: engine.revision(), acceptedJobs: []) != nil,
              !Task.isCancelled else { return nil }
        return status
    }

    /// Cancel the running acquisition through the engine's registry.
    func cancel() {
        guard let document, let live, live.state == .queued || live.state == .running else { return }
        _ = try? document.engine.cancelJob(jobId: live.id)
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
            receipt = nil
            if operation == NetworkJobPresentation.operationID, record.state == .completed, let json = record.resultJson {
                receipt = try? CatalogJSON.decode(Receipt.self, from: json)
            }
            last = record
            if let document { document.activeChat?.workflowJob(record, document: document) }
        }
    }

    /// Hears the engine's job events on the engine's thread and hands them
    /// to the main actor; it never calls the engine.
    private final class Relay: JobObserver, Sendable {
        let forward: @Sendable (UInt64, JobRecord) -> Void
        init(_ forward: @escaping @Sendable (UInt64, JobRecord) -> Void) { self.forward = forward }
        func jobChanged(event: JobEvent) {
            guard let operation = event.job.operationId,
                  NetworkJobPresentation.operationIDs.contains(operation) else { return }
            forward(event.sequence, event.job)
        }
    }
}
