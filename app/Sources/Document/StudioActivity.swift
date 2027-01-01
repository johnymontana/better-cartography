// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation

extension CatalogArea {
    var reviewArea: CatalogAreaKind {
        switch kind {
        case .mapExtent, .currentView: return .typedBounds(bounds: bounds)
        case .routeCorridor(_, let distance, let feature?):
            return .routeCorridor(line: [], distanceM: distance, feature: feature)
        default: return kind
        }
    }
}

enum StudioJobReview {
    case dataset(CatalogSearchModel.Review)
    case recipe(CatalogRecipePlanRequest)
    case source(String)
}

/// Read-only presentation for a single engine registration. A Stop button
/// carries this exact identity, never a lookup for "the current job".
struct StudioJob: Identifiable, Equatable {
    let owner: UUID
    let id: String
    let kind: JobKind
    let title: String
    let state: JobState
    let operation: String?
    let source: NetworkJobPresentation.Source?
    let detail: String
    let fraction: Double?
    let canStop: Bool
    let needsReview: Bool
    let published: [String]
    let recoveryDirectory: String?
    var offline: Bool { operation == "catalog.offline.run" || operation == "terrain.offline.run" }

    // Local and bundled acquisitions still return to Catalog for review.
    var catalogJob: Bool { source != nil || offline }
    var network: Bool { source == .network || offline }
    var live: Bool { [.queued, .running, .cancelling].contains(state) }
    var category: String {
        if let source { return source.rawValue }
        if offline { return "Network" }
        switch kind {
        case .terrainRender: return "Relief"
        case .terrain: return "Terrain"
        case .import: return "Import"
        case .export: return "Export"
        case .model: return "Local model"
        }
    }

    init(_ record: JobRecord, owner: UUID, source: NetworkJobPresentation.Source = .network, stopSent: Bool = false) {
        self.owner = owner
        id = record.id
        kind = record.kind
        operation = record.operationId
        title = String(record.label.prefix(160))
        state = record.state
        published = record.outputs.filter(\.published).map(\.path)
        recoveryDirectory = record.recoveryDirectory
        let late = record.state == .completed && (stopSent || record.cancelRequested)
        let download = NetworkJobPresentation(record: record, stages: [], source: source, stopSent: stopSent)
        let pin = record.operationId == "catalog.offline.run"
        let remoteTerrain = record.operationId == "terrain.offline.run"
        self.source = download?.source
        canStop = [.queued, .running].contains(record.state) && !record.cancelRequested
        needsReview = [.unknownEffect, .failed].contains(record.state) || late
            || download?.partial == true || recoveryDirectory != nil
        fraction = {
            guard record.state == .running, !record.cancelRequested else { return nil }
            if let download { return download.progress }
            guard let p = record.progress, let total = p.total, total > 0 else { return nil }
            return min(1, Double(p.done) / Double(total))
        }()
        switch record.state {
        case .unknownEffect:
            detail = "Result unknown. Check the destination and map before trying again."
        case .failed:
            if pin || remoteTerrain { detail = "Offline preparation failed. Check the layer’s source." }
            else if record.operationId == NetworkJobPresentation.recipeOperationID, download?.source != .network {
                detail = "Grouping failed. Review the saved layers in Catalog."
            } else if let download {
                detail = download.source == .network ? "Download failed. Check the source and access in Catalog." :
                    "Import failed. Check the source in Catalog."
            } else { detail = "Failed. Check the original settings and destination." }
        case .cancelled: detail = download?.detail ?? "Cancelled"
        case .completed:
            let result = pin ? LayerOfflineText.outcome(record) :
                remoteTerrain ? LayerOfflineText.terrainOutcome(record) : "Completed"
            detail = download?.detail ?? (late ? result + " · Stop arrived too late" : result)
        case .cancelling: detail = "Stopping… Waiting for the result."
        case .queued, .running:
            if record.cancelRequested { detail = "Stop requested. Waiting for the result." }
            else if let download { detail = download.detail }
            else if pin { detail = LayerOfflineText.stage(record) }
            else if remoteTerrain { detail = LayerOfflineText.terrainStage(record) }
            else if record.state == .queued { detail = "Waiting to start" }
            else if let p = record.progress {
                let stage = p.stage.replacingOccurrences(of: "_", with: " ")
                detail = p.total.map { "\(stage) · \(p.done.formatted()) of \($0.formatted())" } ?? stage
            } else { detail = "Running" }
        }
    }
}

/// Subscribe before sampling. A notification merely invalidates a snapshot.
/// Only this registration's current registry is read, never the shared journal.
/// No observer callback takes an engine lock or calls back into the bridge.
@MainActor @Observable
final class StudioActivity {
    private(set) var active: [StudioJob] = []
    private(set) var recent: [StudioJob] = []
    private(set) var stopErrors: [String: String] = [:]
    @ObservationIgnored private weak var document: MapDocument?
    @ObservationIgnored private var owner = UUID()
    @ObservationIgnored private var subscription: UUID?
    @ObservationIgnored private var registry: (id: String, sequence: UInt64)?
    @ObservationIgnored private var running: [String: (sequence: UInt64, record: JobRecord)] = [:]
    @ObservationIgnored private var ended = Set<String>()
    @ObservationIgnored private var attempted = Set<String>()
    @ObservationIgnored private var reviews: [String: StudioJobReview] = [:]
    @ObservationIgnored private var stages: [String: () -> (any StudioTerrainStage)?] = [:]
    @ObservationIgnored private var pending = false
    @ObservationIgnored private var reading = false

    init(document: MapDocument) { self.document = document }

    func attach() {
        guard let bridge = document?.agentJobBridge else { return }
        if subscription == nil {
            let token = owner
            subscription = bridge.add(observer: Relay { [weak self] in
                Task { @MainActor in
                    guard let self, self.owner == token else { return }
                    self.refresh()
                }
            })
        }
        refresh()
    }

    func detach() {
        if let subscription { document?.agentJobBridge?.removeObserver(subscription) }
        document?.catalogJobs.detach()
        subscription = nil
        owner = UUID()
        registry = nil
        pending = false
        reading = false
        running.removeAll()
        stages.removeAll()
        attempted.removeAll()
        reviews.removeAll()
        ended.removeAll()
        active.removeAll()
        recent.removeAll()
        stopErrors.removeAll()
    }

    private func refresh() {
        guard let document, subscription != nil else { return }
        if reading { pending = true; return }
        reading = true
        let token = owner
        Task { @MainActor [weak self, engine = document.engine] in
            // Coalesce byte updates. Read the registry away from AppKit.
            try? await Task.sleep(for: .milliseconds(80))
            guard self?.owner == token else { return }
            self?.pending = false
            let value = await Task.detached { engine.jobAdmissionSnapshot() }.value
            guard let self, owner == token else { return }
            reading = false
            reconcile(value)
            if pending { refresh() }
        }
    }

    func reconcile(_ value: JobAdmissionSnapshot) {
        if let registry, registry.id == value.registryId, value.sequence < registry.sequence { return }
        if value.closed { detach(); return }
        if let registry, registry.id != value.registryId {
            detach()
            attach()
            return
        }
        let known = Set(value.jobs.map { $0.job.id })
        ended.formIntersection(known)
        // An open registry lists every live job, but a burst of completions
        // can evict an outcome between reads. Only retire jobs observed in
        // this registry. Feed the unknown result through the normal guards
        // before processing the newer retained receipts.
        if let previous = registry, previous.sequence < value.sequence {
            for (id, seen) in running where seen.sequence <= previous.sequence && !known.contains(id) {
                var missing = seen.record
                missing.state = .unknownEffect
                missing.progress = nil
                missing.resultJson = nil
                receive(missing, sequence: value.sequence)
                reviews[id] = nil
                document?.catalogJobs.forget(id)
            }
        }
        registry = (value.registryId, value.sequence)
        for entry in value.jobs where !ended.contains(entry.job.id) {
            receive(entry.job, sequence: value.sequence)
        }
    }

    func receive(_ record: JobRecord, sequence: UInt64) {
        guard !ended.contains(record.id), running[record.id].map({ $0.sequence < sequence }) ?? true else { return }
        let sent = attempted.contains(record.id)
        var observed = record
        if sent && record.state == .completed { observed.cancelRequested = true }
        document?.catalogJobs.observe(observed, sequence: sequence)
        let source = document?.catalogJobs.source(for: record) ?? .network
        let job = StudioJob(record, owner: owner, source: source, stopSent: sent)
        if job.live {
            running[job.id] = (sequence, record)
            if let index = active.firstIndex(where: { $0.id == job.id }) {
                if active[index] != job { active[index] = job }
            } else { active.append(job) }
        } else {
            ended.insert(job.id)
            stages[job.id] = nil
            attempted.remove(job.id)
            running[job.id] = nil
            active.removeAll { $0.id == job.id }
            stopErrors[job.id] = nil
            // A burst of viewport redraws must not bury a user-started task.
            if job.kind == .terrainRender {
                recent.removeAll { $0.kind == .terrainRender && $0.needsReview == job.needsReview }
            }
            recent.insert(job, at: 0)
            if recent.count > 16 {
                let expired = recent.removeLast().id
                reviews[expired] = nil
                document?.catalogJobs.forget(expired)
            }
        }
    }

    func remember(_ review: StudioJobReview, for id: String) { reviews[id] = review }
    func review(for id: String) -> StudioJobReview? { reviews[id] }

    // Prepared terrain remains a live engine job until Add or Discard.
    // Go through its owner so the preview and the one-use handle retire together.
    func track(_ stage: any StudioTerrainStage, id: String) {
        stages[id] = { [weak stage] in stage?.jobID == id ? stage : nil }
    }

    func hasPreview(_ job: StudioJob) -> Bool {
        job.owner == owner && stages[job.id]?()?.hasPrivateResult == true
    }

    func contains(_ job: StudioJob) -> Bool {
        job.owner == owner && (active + recent).contains(where: { $0.id == job.id })
    }

    @discardableResult func stop(_ job: StudioJob) -> Bool {
        guard job.owner == owner, job.canStop,
              active.contains(where: { $0.id == job.id && $0.canStop }),
              let document, let bridge = document.agentJobBridge,
              !document.engine.documentLifecycleControl().isClosed() else { return false }
        attempted.insert(job.id)
        defer { refresh() }
        if let stage = stages[job.id]?() {
            stage.discardFromActivity()
            return true
        }
        do {
            if try bridge.cancel(jobID: job.id) {
                stopErrors[job.id] = nil
                return true
            }
        } catch {}
        stopErrors[job.id] = "Stop was not confirmed. Check the latest result."
        return false
    }

    private final class Relay: JobObserver, Sendable {
        let notify: @Sendable () -> Void
        init(_ notify: @escaping @Sendable () -> Void) { self.notify = notify }
        func jobChanged(event: JobEvent) { notify() }
    }
}
