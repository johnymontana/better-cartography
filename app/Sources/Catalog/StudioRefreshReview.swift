// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Read-only presentation of engine totals. A missing or duplicate source
/// key never falls back to a row number, name or current selection.
struct StudioRefreshImpact {
    let preview: CatalogRefreshPreview
    init(_ preview: CatalogRefreshPreview) { self.preview = preview }

    var lostLabels: [String] { preview.labelOverrides.lost }
    var retainedLabels: UInt64 { preview.labelOverrides.kept }
    var removed: [String] { preview.removed }
    var ambiguous: [String] { preview.ambiguous }
    var changed: UInt64 { preview.counts.changed }
    var retained: Int { preview.overrides?.kept?.count ?? 0 }
    var previouslyHeld: Int { preview.overrides?.previouslyHeld?.count ?? 0 }
    var geometryChanged: Int { preview.overrides?.geometryChanged?.count ?? 0 }
    var orphaned: Int { preview.overrides?.orphaned?.count ?? 0 }
    var held: Int { preview.overrides?.ambiguous?.count ?? 0 }
    var requiresDecision: Bool {
        let c = preview.counts
        return c.removed > 0 || c.changed > 0 || c.ambiguous > 0 || c.unkeyedLive > 0
            || c.unkeyedCandidate > 0 || !lostLabels.isEmpty || orphaned > 0 || held > 0
            || geometryChanged > 0 || preview.schema.crsFrom != preview.schema.crsTo
            || preview.schema.mapping.contains { $0.kind != "same" }
    }

    func canApply(layer: String, revision: UInt64, locked: Bool, reviewed: Bool) -> Bool {
        !locked && preview.applicable && preview.blockers.isEmpty && layer == preview.layerId
            && revision == preview.revision && (!requiresDecision || reviewed)
    }
}

enum StudioSourceText {
    static func hosts(_ locations: [String]) -> [String] {
        let destinations = locations.compactMap { raw -> String? in
            guard let url = URL(string: raw), let host = url.host, !host.isEmpty,
                  ["http", "https"].contains(url.scheme) else { return nil }
            return host + (url.port.map { ":\($0)" } ?? "")
        }
        return destinations.count == locations.count ? Set(destinations).sorted() : []
    }

    static func availability(_ r: CatalogLayerOfflineReadiness, missing: Bool) -> String {
        if missing { return "Unavailable · check the missing source link" }
        if !r.linkedFiles.isEmpty, case .offline = r.state { return "External file required" }
        return LayerOfflineText.offline(r)
    }

    static func disclosure(_ source: CatalogLayerOfflineReadiness, locations: [String],
                           credential: CatalogCredentialRef = .none) -> String {
        let hosts = hosts(locations)
        let destination = hosts.isEmpty ? "Host unavailable" : hosts.joined(separator: ", ")
        let size: String
        if case .needsNetwork(_, _, let estimate) = source.state {
            size = estimate.value.map(CatalogText.bytes) ?? "Download size unknown"
        } else if case .notPinned(_, let estimate, _) = source.sourcePinning, let n = estimate.value {
            size = CatalogText.bytes(n)
        } else { size = "Download size unknown" }
        return "Download the recorded source files into this map. Requests can reveal the area to the provider.\n\(destination) · \(size)\nAccess · \(CatalogText.credential(credential))\nRequest count and provider fees unknown."
    }

    static func scope(_ source: CatalogLayerOfflineReadiness) -> String {
        if !source.linkedFiles.isEmpty {
            return "This layer depends on external files. Check each link before moving the map."
        }
        switch source.state {
        case .needsNetwork: return "This coverage still needs the network."
        case .offline: return "Local coverage check only. A separate offline package test is still required."
        default: return "Offline coverage is unverified."
        }
    }
}

struct StudioSourceRow: View {
    let name: String
    let detail: String
    init(_ name: String, _ detail: String) { self.name = name; self.detail = detail }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline) {
                Text(name).foregroundStyle(.secondary)
                Spacer(minLength: 8)
                Text(detail).textSelection(.enabled)
            }.fixedSize(horizontal: true, vertical: true)
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.caption).foregroundStyle(.secondary)
                Text(detail).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
        }
        .font(.callout).frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

@MainActor @Observable
final class StudioRefreshReview {
    enum Phase {
        case inspecting
        case request(CatalogDatasetDescriptor)
        case running(String, String)
        case ready(CatalogRefreshPreview)
        case failed(String)
        case stopped(String)
    }

    let document: MapDocument
    let report: CatalogLayerSourceReport
    private(set) var phase: Phase = .inspecting
    private(set) var stopping = false
    private(set) var busy = false
    var keepEdits = true { didSet { if keepEdits != oldValue { reviewed = false } } }
    var reviewed = false
    private let owner: DocumentLifecycleControl
    private let revision: Int
    private var closed = false

    init(document: MapDocument, report: CatalogLayerSourceReport) {
        self.document = document
        self.report = report
        owner = document.engine.documentLifecycleControl()
        revision = document.state.revision
    }

    var current: Bool {
        !closed && !owner.isClosed() && owner.sharesHistoryWith(other: document.engine.documentLifecycleControl())
            && document.state.revision == revision && !document.isLocked && !document.state.isLocked(report.layerId)
            && document.state.layers.contains { $0.id == report.layerId && $0.source?.datasetId == report.snapshot.datasetId }
    }

    var canApply: Bool {
        guard case .ready(let p) = phase, current, !busy else { return false }
        return StudioRefreshImpact(p).canApply(layer: report.layerId, revision: UInt64(clamping: revision),
                                                locked: document.isLocked, reviewed: reviewed)
    }

    /// Only cached metadata is read until the explicit Compare action.
    func inspect() async {
        guard !closed, !busy else { return }
        busy = true
        defer { busy = false }
        stopping = false
        reviewed = false
        keepEdits = true
        phase = .inspecting
        let engine = document.engine
        let report = report
        do {
            let source = try await Task.detached {
                guard let json = try engine.layerSource(layerId: report.layerId),
                      try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json).snapshot == report.snapshot
                else { return nil as CatalogDatasetDescriptor? }
                return try CatalogJSON.decode(CatalogDatasetDescriptor.self,
                    from: engine.catalogDescribe(datasetId: report.snapshot.datasetId))
            }.value
            guard !Task.isCancelled, current, let source, source.id == report.snapshot.datasetId,
                  source.providerId == report.snapshot.providerId else {
                phase = .failed("Source changed. Reopen the current layer’s source.")
                return
            }
            phase = .request(source)
        } catch { phase = .failed("Unable to inspect this source. Check the provider and connection in Catalog.") }
    }

    func compare() async {
        guard case .request(let reviewedSource) = phase, current, !busy else { return }
        busy = true
        defer { busy = false }
        let engine = document.engine
        do {
            let source = try CatalogJSON.decode(CatalogDatasetDescriptor.self,
                from: engine.catalogDescribe(datasetId: report.snapshot.datasetId))
            guard source == reviewedSource, !Task.isCancelled else {
                phase = .failed("Provider details changed. Inspect the new request before continuing.")
                return
            }
            let id = try engine.catalogRefreshPreview(layerId: report.layerId, idempotencyKey: nil)
            document.studioActivity.remember(.source(report.layerId), for: id)
            document.catalogJobs.attach()
            phase = .running(id, "Starting")
            while !owner.isClosed() {
                // Hiding the sheet leaves the request running. The terminal
                // result is still reconciled and an unseen preview released.
                guard let record = engine.jobRecord(jobId: id) else {
                    phase = .failed("The preview job was not found. Check Activity.")
                    return
                }
                switch record.state {
                case .queued, .running, .cancelling:
                    phase = .running(id, LayerRefreshText.progress(record))
                case .completed:
                    guard let result = record.resultJson else {
                        phase = .failed("The preview has no result.")
                        return
                    }
                    let p = try CatalogJSON.decode(CatalogRefreshPreview.self, from: result)
                    guard p.jobId == id, p.layerId == report.layerId, p.datasetId == source.id,
                          p.providerId == source.providerId, p.fromRelease == report.snapshot.release,
                          p.toRelease == source.release, current, !stopping else {
                        if p.jobId == id { _ = try engine.catalogRefreshDiscard(refreshId: p.refreshId) }
                        phase = stopping ? .stopped("Stop arrived after comparison. The preview was discarded.")
                            : .failed("Source or map changed. Reopen the current layer’s source.")
                        return
                    }
                    phase = .ready(p)
                    return
                case .cancelled: phase = .stopped("Stopped. No data was replaced."); return
                case .failed: phase = .failed("Comparison failed. Check provider access or retry. The layer is unchanged."); return
                case .unknownEffect: phase = .failed("Unknown outcome. Check Activity and the layer before continuing."); return
                }
                // A cancelled view task must not spin on the main actor
                // while the worker acknowledges Stop.
                await Task.detached { try? await Task.sleep(for: .milliseconds(150)) }.value
            }
        } catch {
            phase = .failed("Cannot compare this source. Check the saved feature key, usage terms and provider access.")
        }
    }

    func stop() {
        guard case .running(let id, _) = phase, !stopping else { return }
        stopping = true
        _ = try? document.engine.cancelJob(jobId: id)
    }

    func close() {
        closed = true
        discard()
    }

    func discard() {
        if case .ready(let p) = phase {
            _ = try? document.engine.catalogRefreshDiscard(refreshId: p.refreshId)
            phase = .stopped("Preview discarded. No data was replaced.")
        }
    }

    func apply() -> Bool {
        guard canApply, case .ready(let preview) = phase else { return false }
        let request = CatalogRefreshApplyRequest(refreshId: preview.refreshId,
            edits: keepEdits ? "keep_mine" : "take_theirs", mapping: nil)
        let applied = document.performScopedEngineEdit(LayerRefreshText.undoName(preview),
            changesSchema: true, expectedHistory: owner, onError: { [weak self] _ in
                self?.discard()
                self?.phase = .failed("The source couldn’t be replaced. Review the current layer and request again.")
            }) { engine, _ in
            _ = try engine.catalogRefreshApply(requestJson: try CatalogJSON.encodeText(request))
            return true
        }
        if applied { phase = .stopped("Refresh applied. Undo restores the previous snapshot.") }
        return applied
    }
}
