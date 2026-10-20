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
    @ObservationIgnored private weak var document: MapDocument?
    @ObservationIgnored private var subscription: UUID?
    @ObservationIgnored private var relay: Relay?

    init(document: MapDocument) {
        self.document = document
    }

    /// Read the engine's current jobs, then follow its events. Called by
    /// the pill and the card when they appear; idempotent.
    func attach() {
        guard let document, subscription == nil, let bridge = document.agentJobBridge else { return }
        for record in document.engine.jobList() { observe(record) }
        let relay = Relay { [weak self] record in
            Task { @MainActor in self?.observe(record) }
        }
        self.relay = relay
        subscription = bridge.add(observer: relay)
    }

    func detach() {
        if let subscription { document?.agentJobBridge?.removeObserver(subscription) }
        subscription = nil
        relay = nil
    }

    /// Cancel the running acquisition through the engine's registry.
    func cancel() {
        guard let document, let live, live.state == .queued || live.state == .running else { return }
        _ = try? document.engine.cancelJob(jobId: live.id)
    }

    func observe(_ record: JobRecord) {
        guard record.operationId == NetworkJobPresentation.operationID else { return }
        switch record.state {
        case .queued, .running, .cancelling:
            live = record
        case .completed, .failed, .cancelled, .unknownEffect:
            if live?.id == record.id || live == nil { live = nil }
            last = record
        }
    }

    /// Hears the engine's job events on the engine's thread and hands them
    /// to the main actor; it never calls the engine.
    private final class Relay: JobObserver, Sendable {
        let forward: @Sendable (JobRecord) -> Void
        init(_ forward: @escaping @Sendable (JobRecord) -> Void) { self.forward = forward }
        func jobChanged(event: JobEvent) {
            guard event.job.operationId == NetworkJobPresentation.operationID else { return }
            forward(event.job)
        }
    }
}
