// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation
import SwiftUI

// MARK: Engine JSON (#359)

/// `catalog.offline.describe`'s `OfflineReadinessReport`, as
/// `Engine.catalogOfflineReadiness(layerId:)` returns it.
struct CatalogOfflineReport: Codable, Equatable, Sendable {
    var ready: Bool
    var layers: [CatalogLayerOfflineReadiness]
}

struct CatalogLayerOfflineReadiness: Codable, Equatable, Sendable {
    var layerId: String
    var layerName: String
    var kind: String
    var state: CatalogOfflineState
    var coveredArea: CatalogGeographicBounds?
    var requestedArea: CatalogArea?
    var linkedFiles: [String]
    var sourcePinning: CatalogSourcePinning
    var mapDelivery: String?
    var tileSource: String?
}

/// A size that may be unknown, with why.
struct CatalogBytesEstimate: Codable, Equatable, Sendable {
    var value: UInt64?
    var reason: String?
}

enum CatalogOfflineState: Codable, Equatable, Sendable {
    case offline
    case needsNetwork(reason: String, owner: String?, bytesEstimate: CatalogBytesEstimate)
    case unknown(reason: String)
    case other(String)

    private enum Keys: String, CodingKey { case state, reason, owner, bytesEstimate }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let state = try c.decode(String.self, forKey: .state)
        switch state {
        case "offline": self = .offline
        case "needs_network":
            self = .needsNetwork(
                reason: try c.decode(String.self, forKey: .reason),
                owner: try c.decodeIfPresent(String.self, forKey: .owner),
                bytesEstimate: try c.decode(CatalogBytesEstimate.self, forKey: .bytesEstimate))
        case "unknown": self = .unknown(reason: try c.decode(String.self, forKey: .reason))
        default: self = .other(state)
        }
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .offline: try c.encode("offline", forKey: .state)
        case let .needsNetwork(reason, owner, estimate):
            try c.encode("needs_network", forKey: .state)
            try c.encode(reason, forKey: .reason)
            try c.encode(owner, forKey: .owner)
            try c.encode(estimate, forKey: .bytesEstimate)
        case .unknown(let reason):
            try c.encode("unknown", forKey: .state)
            try c.encode(reason, forKey: .reason)
        case .other(let state): try c.encode(state, forKey: .state)
        }
    }
}

/// A source file that is not (or cannot be) pinned, and why.
struct CatalogOfflineGap: Codable, Equatable, Sendable {
    var location: String?
    var code: String
    var reason: String
}

enum CatalogSourcePinning: Codable, Equatable, Sendable {
    case notApplicable
    case pinned(files: UInt32, bytes: UInt64)
    case partial(files: UInt32, bytes: UInt64, gaps: [CatalogOfflineGap])
    case notPinned(pinnable: UInt32, bytesEstimate: CatalogBytesEstimate, gaps: [CatalogOfflineGap])
    case other(String)

    private enum Keys: String, CodingKey { case state, files, bytes, gaps, pinnable, bytesEstimate }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let state = try c.decode(String.self, forKey: .state)
        switch state {
        case "not_applicable": self = .notApplicable
        case "pinned":
            self = .pinned(files: try c.decode(UInt32.self, forKey: .files),
                           bytes: try c.decode(UInt64.self, forKey: .bytes))
        case "partial":
            self = .partial(files: try c.decode(UInt32.self, forKey: .files),
                            bytes: try c.decode(UInt64.self, forKey: .bytes),
                            gaps: try c.decode([CatalogOfflineGap].self, forKey: .gaps))
        case "not_pinned":
            self = .notPinned(pinnable: try c.decode(UInt32.self, forKey: .pinnable),
                              bytesEstimate: try c.decode(CatalogBytesEstimate.self, forKey: .bytesEstimate),
                              gaps: try c.decode([CatalogOfflineGap].self, forKey: .gaps))
        default: self = .other(state)
        }
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .notApplicable: try c.encode("not_applicable", forKey: .state)
        case let .pinned(files, bytes):
            try c.encode("pinned", forKey: .state)
            try c.encode(files, forKey: .files); try c.encode(bytes, forKey: .bytes)
        case let .partial(files, bytes, gaps):
            try c.encode("partial", forKey: .state)
            try c.encode(files, forKey: .files); try c.encode(bytes, forKey: .bytes)
            try c.encode(gaps, forKey: .gaps)
        case let .notPinned(pinnable, estimate, gaps):
            try c.encode("not_pinned", forKey: .state)
            try c.encode(pinnable, forKey: .pinnable); try c.encode(estimate, forKey: .bytesEstimate)
            try c.encode(gaps, forKey: .gaps)
        case .other(let state): try c.encode(state, forKey: .state)
        }
    }
}

/// `catalog.offline.run`'s result (`OfflineOutcome`), in `JobRecord.resultJson`.
struct CatalogOfflineOutcome: Codable, Equatable, Sendable {
    struct Pinned: Codable, Equatable, Sendable {
        var location: String
        var path: String
        var sha256: String
        var bytes: UInt64
    }
    var jobId: String
    var layerId: String
    var pinned: [Pinned]
    var verifiedImageSha256: String?
    var alreadyPinned: Int
    var verifiedSubsetSha256: String?
    var gaps: [CatalogOfflineGap]
    var coveredArea: CatalogGeographicBounds?
}

/// `terrain.offline.run`'s result (`TerrainOfflineOutcome`, #318), in
/// `JobRecord.resultJson`.
struct TerrainOfflineOutcome: Codable, Equatable, Sendable {
    struct Materialised: Codable, Equatable, Sendable {
        var location: String
        var path: String
        var sha256: String
        var bytes: UInt64
    }
    var jobId: String
    var layerId: String
    var materialised: [Materialised]
    var requestedArea: CatalogGeographicBounds
    var coveredArea: CatalogGeographicBounds
    var bytes: UInt64
    var encoding: String
}

// MARK: Text

/// The offline rows' text, from the engine's report and job records: pure,
/// so tests check it without a view. Every reason is the engine's.
enum LayerOfflineText {
    static let operationID = "catalog.offline.run"

    /// The job a section follows: a catalog layer's pinning (#359) or a
    /// remote terrain layer's copy into the map (#318).
    static func operationID(for operation: LayerOfflineModel.Operation) -> String {
        switch operation {
        case .catalog: operationID
        case .terrain: "terrain.offline.run"
        }
    }

    /// Whether Prepare Offline has anything to do for a remote terrain
    /// layer: its readiness says it needs the network.
    static func canPrepareTerrain(_ r: CatalogLayerOfflineReadiness) -> Bool {
        if case .needsNetwork = r.state { return r.kind == "terrain" }
        return false
    }

    /// The terrain job's stage line while it runs.
    static func terrainStage(_ record: JobRecord) -> String {
        if record.state == .cancelling || record.cancelRequested { return "Cancelling · nothing is copied" }
        guard let p = record.progress else { return "Waiting to start" }
        switch p.stage {
        case "resolve_assets": return "Checking the remote elevation"
        case "download":
            let total = p.total.map(NetworkJobPresentation.bytes) ?? "an unknown size"
            return "Downloading · \(NetworkJobPresentation.bytes(p.done)) of \(total)"
        case "verify": return "Verifying the elevation"
        case "materialise": return "Copying into the map"
        case "commit": return "Adding to the map"
        default: return p.stage
        }
    }

    /// The outcome of a finished terrain job.
    static func terrainOutcome(_ record: JobRecord) -> String {
        switch record.state {
        case .completed:
            guard let json = record.resultJson,
                  let o = try? CatalogJSON.decode(TerrainOfflineOutcome.self, from: json) else {
                return "Prepared"
            }
            let files = o.materialised.count == 1 ? "1 file" : "\(o.materialised.count) files"
            return "Copied \(files) into the map · \(CatalogText.bytes(o.bytes)) downloaded · covers \(area(o.coveredArea))"
        case .cancelled: return "Cancelled · nothing was copied"
        case .failed, .unknownEffect: return record.diagnostic ?? "Failed · nothing was copied"
        default: return terrainStage(record)
        }
    }

    /// `9.9–10.1° E, 49.9–50.1° N`.
    static func area(_ b: CatalogGeographicBounds) -> String {
        "\(span(b.west, b.east, positive: "E", negative: "W")), \(span(b.south, b.north, positive: "N", negative: "S"))"
    }

    private static func span(_ low: Double, _ high: Double, positive: String, negative: String) -> String {
        let format = { (v: Double) in abs(v).formatted(.number.precision(.fractionLength(2))) }
        let side = { (v: Double) in v < 0 ? negative : positive }
        if side(low) == side(high) {
            return "\(format(low))–\(format(high))° \(side(high))"
        }
        return "\(format(low))° \(side(low))–\(format(high))° \(side(high))"
    }

    /// The Offline row: `Ready · covers …`, `Needs network: <reason>`, …
    static func offline(_ r: CatalogLayerOfflineReadiness) -> String {
        switch r.state {
        case .offline:
            if r.tileSource == "PMTiles", let bounds = r.coveredArea {
                return "Local archive · bounds \(area(bounds))"
            }
            return r.coveredArea.map { "Ready · covers \(area($0))" } ?? "Ready"
        case let .needsNetwork(reason, owner, _):
            return owner.map { "Needs network: \(reason) (\($0))" } ?? "Needs network: \(reason)"
        case .unknown(let reason): return "Unknown: \(reason)"
        case .other(let state): return state
        }
    }

    /// The Source files row; `nil` for a layer that is not a catalog layer.
    static func sourceFiles(_ r: CatalogLayerOfflineReadiness) -> String? {
        switch r.sourcePinning {
        case .notApplicable: return nil
        case let .pinned(files, bytes):
            return "\(files) pinned · \(CatalogText.bytes(bytes))"
        case let .partial(files, bytes, gaps):
            return "\(files) pinned · \(CatalogText.bytes(bytes)) · \(gaps.count) not pinned"
        case let .notPinned(pinnable, estimate, _):
            if pinnable == 0 { return "Not pinned · \(estimate.reason ?? "no file can be pinned")" }
            if let value = estimate.value { return "Not pinned · about \(CatalogText.bytes(value))" }
            return "Unknown size: \(estimate.reason ?? "not given")"
        case .other(let state): return state
        }
    }

    /// The gaps, one line each: `<file>: <reason>`.
    static func gaps(_ r: CatalogLayerOfflineReadiness) -> [String] {
        let gaps: [CatalogOfflineGap] = switch r.sourcePinning {
        case .partial(_, _, let gaps), .notPinned(_, _, let gaps): gaps
        default: []
        }
        return gaps.map(gapLine)
    }

    static func gapLine(_ gap: CatalogOfflineGap) -> String {
        let name = gap.location.flatMap { URL(string: $0)?.lastPathComponent } ?? "Source"
        return "\(name): \(gap.reason)"
    }

    /// Whether Prepare Offline has anything to do.
    static func canPrepare(_ r: CatalogLayerOfflineReadiness) -> Bool {
        if r.mapDelivery != nil, case .offline = r.state { return true }
        return switch r.sourcePinning {
        case .notPinned(let pinnable, _, _): pinnable > 0
        case .partial(_, _, let gaps): gaps.contains { $0.code == "missing_in_package" }
        default: false
        }
    }

    /// The job's stage line while it runs.
    static func stage(_ record: JobRecord) -> String {
        if record.state == .cancelling || record.cancelRequested { return "Cancelling · nothing is pinned" }
        guard let p = record.progress else { return "Waiting to start" }
        switch p.stage {
        case "resolve_assets": return "Checking source files"
        case "download":
            let total = p.total.map(NetworkJobPresentation.bytes) ?? "an unknown size"
            return "Downloading · \(NetworkJobPresentation.bytes(p.done)) of \(total)"
        case "verify": return "Verifying SHA-256"
        case "verify_image": return "Verifying the local display image"
        case "verify_subset": return "Checking local subset SHA-256"
        case "pin": return "Pinning into the project"
        default: return p.stage
        }
    }

    /// Why Prepare Offline started nothing: the engine's refusal, as given.
    static func refusal(_ reason: String) -> String {
        "Not started · \(reason)"
    }

    /// The outcome of a finished job.
    static func outcome(_ record: JobRecord) -> String {
        switch record.state {
        case .completed:
            guard let json = record.resultJson,
                  let o = try? CatalogJSON.decode(CatalogOfflineOutcome.self, from: json) else {
                return "Prepared"
            }
            if o.verifiedImageSha256 != nil { return "Local image verified · No new tiles downloaded" }
            if let hash = o.verifiedSubsetSha256 { return "Local subset verified · \(hash)" }
            if o.pinned.isEmpty { return "Nothing new to pin" }
            let bytes = o.pinned.reduce(UInt64(0)) { $0 + $1.bytes }
            let files = o.pinned.count == 1 ? "1 file" : "\(o.pinned.count) files"
            return "Pinned \(files) · \(CatalogText.bytes(bytes))"
        case .cancelled: return "Cancelled · nothing was pinned"
        case .failed, .unknownEffect: return record.diagnostic ?? "Failed · nothing was pinned"
        default: return stage(record)
        }
    }
}

// MARK: Model

/// The document's Prepare Offline jobs for one layer, as `CatalogJobModel`
/// follows acquisitions: the engine's records as they arrive, Cancel to its
/// registry. No preparation logic lives here.
@MainActor @Observable
final class LayerOfflineModel {
    /// Which job the model follows and starts.
    enum Operation: Sendable { case catalog, terrain }

    let operation: Operation
    private(set) var live: JobRecord?
    private(set) var last: JobRecord?
    /// The engine's refusal of the last Prepare Offline, until the next
    /// job or report; nothing started.
    private(set) var refusal: String?
    /// Bumped when a job ends, so the view reads the report again.
    private(set) var generation = 0
    let layerID: String
    @ObservationIgnored private weak var document: MapDocument?
    @ObservationIgnored private var subscription: UUID?
    @ObservationIgnored private var relay: Relay?
    @ObservationIgnored private var sequences: [String: UInt64] = [:]
    @ObservationIgnored private var ended: Set<String> = []

    init(document: MapDocument, layerID: String, operation: Operation = .catalog) {
        self.document = document
        self.layerID = layerID
        self.operation = operation
    }

    func attach() {
        guard let document, subscription == nil, let bridge = document.agentJobBridge else { return }
        let relay = Relay(operationID: LayerOfflineText.operationID(for: operation)) { [weak self] sequence, record in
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

    /// Start Prepare Offline; an engine refusal (nothing started) is kept
    /// in `refusal` for the section to show.
    func prepare() {
        guard let document, live == nil else { return }
        guard !document.isLocked, !document.state.isLocked(layerID) else {
            refusal = "Unlock the map and layer before preparing source files."
            return
        }
        do {
            let id = switch operation {
            case .catalog: try document.engine.catalogOfflineRun(layerId: layerID, idempotencyKey: nil)
            case .terrain: try document.engine.terrainOfflineRun(layerId: layerID, idempotencyKey: nil)
            }
            refusal = nil
            started.insert(id)
            document.studioActivity.remember(.source(layerID), for: id)
            for record in document.engine.jobList() { observe(record) }
        } catch {
            refusal = CatalogText.message(error)
        }
    }

    /// The report was read again: an earlier refusal no longer applies.
    func clearRefusal() { refusal = nil }

    func cancel() {
        guard let document, let live, live.state == .queued || live.state == .running else { return }
        _ = try? document.engine.cancelJob(jobId: live.id)
    }

    /// Apply `record` when it is this layer's preparation; never moves a job
    /// back from a terminal state.
    func observe(_ record: JobRecord, sequence: UInt64? = nil) {
        guard record.operationId == LayerOfflineText.operationID(for: operation),
              !ended.contains(record.id), belongs(record) else { return }
        if let sequence {
            if let seen = sequences[record.id], seen >= sequence { return }
            sequences[record.id] = sequence
        } else if sequences[record.id] != nil {
            return
        }
        refusal = nil
        switch record.state {
        case .queued, .running, .cancelling:
            live = record
        case .completed, .failed, .cancelled, .unknownEffect:
            ended.insert(record.id)
            sequences[record.id] = nil
            if live?.id == record.id || live == nil { live = nil }
            last = record
            generation &+= 1
        }
    }

    /// A completed job names its layer in the result; before that, the job
    /// this model started, or one the engine's registry says works on this
    /// layer (started by the assistant or another row), by layer id: two
    /// layers of one name or a rename never cross jobs.
    private func belongs(_ record: JobRecord) -> Bool {
        if let json = record.resultJson {
            let layer: String? = switch operation {
            case .catalog: (try? CatalogJSON.decode(CatalogOfflineOutcome.self, from: json))?.layerId
            case .terrain: (try? CatalogJSON.decode(TerrainOfflineOutcome.self, from: json))?.layerId
            }
            if let layer { return layer == layerID }
        }
        if started.contains(record.id) { return true }
        if let known = layers[record.id] { return known == layerID }
        guard let layer = document?.engine.jobLayerId(jobId: record.id) else { return false }
        layers[record.id] = layer
        return layer == layerID
    }

    @ObservationIgnored private var started: Set<String> = []
    /// Job id → the layer the engine says it works on (fixed at registration).
    @ObservationIgnored private var layers: [String: String] = [:]

    private final class Relay: JobObserver, Sendable {
        let operationID: String
        let forward: @Sendable (UInt64, JobRecord) -> Void
        init(operationID: String, _ forward: @escaping @Sendable (UInt64, JobRecord) -> Void) {
            self.operationID = operationID
            self.forward = forward
        }
        func jobChanged(event: JobEvent) {
            guard event.job.operationId == operationID else { return }
            forward(event.sequence, event.job)
        }
    }
}

// MARK: View

/// Prepare Offline in the layer inspector's Source section (#359, CAT-06).
/// No concept board shows it: it follows board 06's Source rows
/// (`design/native-v0.2/boards/06-imported-layers.jpg`) and board 16's
/// Source actions. The engine composes every reason; this view lays out
/// `Engine.catalogOfflineReadiness` and the job's records.
struct LayerOfflineSection: View {
    let document: MapDocument
    let layerID: String
    /// `.terrain` in a terrain layer's Data tab (#318): Prepare Offline
    /// copies its remote DEM into the map.
    var operation: LayerOfflineModel.Operation = .catalog
    var hasSubset = false
    var locations: [String] = []
    var credential: CatalogCredentialRef = .none
    var missingLink = false
    @State private var confirming = false
    @State private var reviewedKey: String?

    @State private var model: LayerOfflineModel?
    @State private var report: CatalogLayerOfflineReadiness?
    @State private var error: String?

    private var key: String {
        "\(layerID)#\(document.state.refreshGeneration)#\(model?.generation ?? 0)"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let report, report.layerId == layerID {
                rows(report)
            } else if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
        .task(id: key) {
            // The section is reused when another layer is selected.
            if model?.layerID != layerID || model?.operation != operation {
                model?.detach()
                model = LayerOfflineModel(document: document, layerID: layerID, operation: operation)
            }
            model?.attach()
            model?.clearRefusal()
            await load()
        }
        .onChange(of: key) { confirming = false; reviewedKey = nil }
        .onDisappear { model?.detach() }
    }

    private func load() async {
        let token = key
        let id = layerID
        let engine = document.engine
        report = nil
        error = nil
        do {
            let value = try await Task.detached {
                let json = try engine.catalogOfflineReadiness(layerId: id)
                return try CatalogJSON.decode(CatalogOfflineReport.self, from: json).layers.first { $0.layerId == id }
            }.value
            guard !Task.isCancelled, token == key else { return }
            report = value
            if value == nil { error = "No offline report for this layer." }
        } catch {
            guard !Task.isCancelled, token == key else { return }
            self.error = CatalogText.message(error)
        }
    }

    @ViewBuilder private func rows(_ r: CatalogLayerOfflineReadiness) -> some View {
        Divider()
        StudioHeading("Offline coverage")
        StudioSourceRow("Working layer", StudioSourceText.availability(r, missing: missingLink))
        if let source = r.tileSource {
            StudioSourceRow("Display tiles", source)
            if !r.linkedFiles.isEmpty {
                Text("Keep the linked archive available. Its bounds may include gaps.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        if let delivery = r.mapDelivery {
            StudioSourceRow("Display", delivery)
            Button("Check Offline Status") { Task { await load() } }
                .help("Check this copy and its coverage locally. No tiles are downloaded.")
        }
        if let files = LayerOfflineText.sourceFiles(r) {
            StudioSourceRow("Source files", files)
        }
        Text(StudioSourceText.scope(r)).font(.caption).foregroundStyle(.secondary)
        ForEach(Array(r.linkedFiles.enumerated()), id: \.offset) { _, file in
            StudioSourceRow("External file", URL(fileURLWithPath: file).lastPathComponent)
        }
        ForEach(Array(LayerOfflineText.gaps(r).enumerated()), id: \.offset) { _, line in
            Label(line, systemImage: "exclamationmark.circle")
                .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
        }
        if operation == .catalog, hasSubset || r.mapDelivery != nil || LayerOfflineText.sourceFiles(r) != nil {
            job(r)
        } else if operation == .terrain,
                  LayerOfflineText.canPrepareTerrain(r) || model?.live != nil || model?.last != nil {
            job(r)
        }
    }

    private func canPrepare(_ r: CatalogLayerOfflineReadiness) -> Bool {
        switch operation {
        case .catalog: hasSubset || LayerOfflineText.canPrepare(r)
        case .terrain: LayerOfflineText.canPrepareTerrain(r)
        }
    }

    private func prepareHelp(_ r: CatalogLayerOfflineReadiness) -> String {
        if r.mapDelivery != nil { return "Verify a stored display image locally, without downloading tiles" }
        if hasSubset { return "Check the saved fields and geometries against the local SHA-256 without downloading" }
        return switch (operation, canPrepare(r)) {
        case (.catalog, true): "Download and pin this layer's source files into the project"
        case (.catalog, false): "Nothing to pin"
        case (.terrain, true): "Download the elevation this layer's grid needs into the map"
        case (.terrain, false): "The elevation is already on this Mac"
        }
    }

    private func stage(_ record: JobRecord) -> String {
        operation == .terrain ? LayerOfflineText.terrainStage(record) : LayerOfflineText.stage(record)
    }

    private func outcome(_ record: JobRecord) -> String {
        operation == .terrain ? LayerOfflineText.terrainOutcome(record) : LayerOfflineText.outcome(record)
    }

    @ViewBuilder private func job(_ r: CatalogLayerOfflineReadiness) -> some View {
        let live = model?.live
        if let live {
            HStack {
                ProgressView(value: fraction(live)) {
                    Text(stage(live)).font(.caption).monospacedDigit()
                }
                Button("Cancel") { model?.cancel() }
                    .controlSize(.small)
                    .disabled(live.cancelRequested || live.state == .cancelling)
                    .accessibilityLabel("Cancel Prepare Offline")
            }
        } else {
            if let refusal = model?.refusal {
                Label(LayerOfflineText.refusal(refusal), systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.red).textSelection(.enabled)
            }
            let local = hasSubset || r.mapDelivery != nil
            let unresolved = !local && StudioSourceText.hosts(locations).isEmpty
            if canPrepare(r) && unresolved {
                Text("The download destination is unavailable. Check the source before preparing it.").font(.caption)
            }
            HStack {
                if let last = model?.last, model?.refusal == nil {
                    Text(outcome(last)).font(.caption)
                        .foregroundStyle(last.state == .completed ? Color.secondary : Color.red)
                        .textSelection(.enabled)
                }
                Spacer()
                Button(local ? (hasSubset ? "Verify Local Subset" : "Verify Local Image") : "Prepare Offline…") {
                    guard r == report, model?.layerID == r.layerId, layerID == r.layerId, canPrepare(r) else { return }
                    if local {
                        model?.prepare()
                        return
                    }
                    reviewedKey = key
                    confirming = true
                }
                .controlSize(.small)
                .disabled(unresolved || !canPrepare(r) || document.isLocked || document.state.isLocked(layerID))
                .help(prepareHelp(r))
                .alert("Prepare \(r.layerName) offline?", isPresented: $confirming) {
                    Button("Download") {
                        guard !local, !unresolved, reviewedKey == key, r == report, model?.layerID == r.layerId,
                              layerID == r.layerId, canPrepare(r) else { return }
                        model?.prepare()
                    }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(StudioSourceText.disclosure(r, locations: locations, credential: credential))
                }
            }
        }
    }

    private func fraction(_ record: JobRecord) -> Double? {
        guard record.progress?.stage == "download", let p = record.progress, let total = p.total, total > 0 else {
            return nil
        }
        return min(1, Double(p.done) / Double(total))
    }
}
