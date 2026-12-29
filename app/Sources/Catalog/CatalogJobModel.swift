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
    @ObservationIgnored private weak var document: MapDocument?
    /// The newest event sequence applied per job id. Events reach the main
    /// actor through separate tasks, which need not run in order.
    @ObservationIgnored private var sequences: [String: UInt64] = [:]
    /// Jobs seen in a terminal state; a terminal state is final.
    @ObservationIgnored private var ended: Set<String> = []

    init(document: MapDocument) {
        self.document = document
    }

    /// Activity owns the single document registration and updates the
    /// catalog projection from that same journal-free snapshot.
    func attach() { document?.studioActivity.attach() }

    func detach() {
        sequences.removeAll()
        ended.removeAll()
        live = nil
        last = nil
    }

    /// Cancel the running acquisition through the engine's registry.
    func cancel(id: String) {
        guard let document, let live, live.id == id, !live.cancelRequested,
              live.state == .queued || live.state == .running else { return }
        _ = try? document.agentJobBridge?.cancel(jobID: id)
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
            last = record
            if let document { document.activeChat?.workflowJob(record, document: document) }
        }
    }
}
