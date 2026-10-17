// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The host context the app pushes into the engine (#323): what the user
/// has selected and is looking at, with the engine's own field names
/// (`schemas/context.schema.json#/$defs/HostContext`). The engine never
/// infers a selection; the agent grounds "this layer" on this record.
struct HostContextPayload: Codable, Equatable, Sendable {
    /// A `[layer_id, feature_id]` pair, encoded as a two-element array.
    struct FeatureRef: Codable, Equatable, Sendable {
        let layerID: String
        let featureID: Int64

        init(layerID: String, featureID: Int64) {
            self.layerID = layerID
            self.featureID = featureID
        }

        init(from decoder: any Decoder) throws {
            var pair = try decoder.unkeyedContainer()
            layerID = try pair.decode(String.self)
            featureID = try pair.decode(Int64.self)
        }

        func encode(to encoder: any Encoder) throws {
            var pair = encoder.unkeyedContainer()
            try pair.encode(layerID)
            try pair.encode(featureID)
        }
    }

    struct Extent: Codable, Equatable, Sendable {
        let minX: Double
        let minY: Double
        let maxX: Double
        let maxY: Double

        enum CodingKeys: String, CodingKey {
            case minX = "min_x", minY = "min_y", maxX = "max_x", maxY = "max_y"
        }
    }

    let documentID: String
    let revision: UInt64
    let selectedLayerIDs: [String]
    let selectedFeatureIDs: [FeatureRef]
    let selectedLabelIDs: [FeatureRef]
    let viewExtent: Extent
    /// `[width, height]` in points.
    let canvasSize: [UInt32]

    enum CodingKeys: String, CodingKey {
        case documentID = "document_id"
        case revision
        case selectedLayerIDs = "selected_layer_ids"
        case selectedFeatureIDs = "selected_feature_ids"
        case selectedLabelIDs = "selected_label_ids"
        case viewExtent = "view_extent"
        case canvasSize = "canvas_size"
    }

    func json() throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return String(decoding: try encoder.encode(self), as: UTF8.self)
    }
}

/// Captures UI selection on MainActor, then publishes it on an ordered worker.
/// The actual engine method checks the captured lifecycle and revision under
/// Session; a reopened map cannot borrow a queued context with the same UUID.
@MainActor
final class HostContextSync {
    typealias Publisher = @Sendable (Engine, DocumentLifecycleControl, String, UInt64) throws -> Void

    private let state: DocumentState
    private let engine: Engine
    private let publish: Publisher
    private let queue = DispatchQueue(label: "com.bettercartography.host-context", qos: .userInitiated)
    private let lifetime = HostContextPushLifetime()
    private var running = false
    private var stopped = false
    private var needsTrackedPush = false
    private var trackingTask: Task<Void, Never>?
    private var lastIncarnation: String?
    private var requestSequence: UInt64 = 0
    private var acknowledgedSequence: UInt64 = 0
    private var acknowledgedGeneration: UInt64?
    private var selectionBinding: AgentChatSubmissionContext? = nil
    private(set) var lastPushed: HostContextPayload?

    init(state: DocumentState, engine: Engine,
         publish: @escaping Publisher = { engine, control, json, revision in
             try engine.setNativeHostContextForLifecycle(control: control, json: json,
                                                         expectedRevision: revision)
         }) {
        self.state = state
        self.engine = engine
        self.publish = publish
    }

    deinit { lifetime.advance() }

    /// Uses only UI state and the cached lifecycle mirror, never Engine.session.
    static func payload(state: DocumentState, engine: Engine) -> HostContextPayload {
        payload(state: state, lifecycle: engine.documentLifecycleControl())
    }

    static func payload(state: DocumentState, lifecycle: DocumentLifecycleControl) -> HostContextPayload {
        let features: [HostContextPayload.FeatureRef] = state.selectedFeatureLayerID.map { layer in
            state.selectedFeatureIDs.sorted().map { .init(layerID: layer, featureID: $0) }
        } ?? []
        let labels: [HostContextPayload.FeatureRef] = state.selectedLabel.map {
            [.init(layerID: $0.layerID, featureID: $0.featureID)]
        } ?? []
        let extent = state.extent
        return HostContextPayload(
            documentID: lifecycle.documentId(),
            revision: UInt64(clamping: state.revision),
            selectedLayerIDs: state.selectedLayerIDs.sorted(),
            selectedFeatureIDs: features,
            selectedLabelIDs: labels,
            viewExtent: .init(minX: extent.minX, minY: extent.minY, maxX: extent.maxX, maxY: extent.maxY),
            canvasSize: [UInt32(clamping: Int(state.canvasSize.width.rounded())),
                         UInt32(clamping: Int(state.canvasSize.height.rounded()))])
    }

    func start() {
        guard !running else { return }
        running = true
        stopped = false
        track()
    }

    /// Revokes queued work and its UI acknowledgements without an engine wait.
    /// Close separately invalidates the captured epoch at actual publication.
    func stop() {
        running = false
        stopped = true
        needsTrackedPush = false
        selectionBinding = nil
        lifetime.advance()
    }

    /// Installing native submission input neither publishes synchronously nor
    /// holds an engine/policy permit. Preparation must await flush afterwards.
    func bindSelection(_ context: AgentChatSubmissionContext) throws {
        guard !stopped else { throw CancellationError() }
        try context.validate(lifecycle: engine.documentLifecycleControl())
        guard selectionBinding != context else { return }
        selectionBinding = context
        invalidateSelectionPublication()
    }

    /// Read the one actual producer binding, never an inferred UI owner.
    func matchesSelection(_ context: AgentChatSubmissionContext) -> Bool {
        let current = engine.documentLifecycleControl()
        return !stopped && !current.isClosed() && current.documentId() == context.documentID
            && current.incarnationId() == context.incarnation && selectionBinding == context
    }

    /// An old terminal callback cannot retire the context of a newer request.
    @discardableResult
    func releaseSelection(requestID: UUID, incarnation: String) -> Bool {
        guard let current = selectionBinding, current.requestID == requestID,
              current.incarnation == incarnation else { return false }
        selectionBinding = nil
        invalidateSelectionPublication()
        return true
    }

    private func invalidateSelectionPublication() {
        lifetime.advance()
        acknowledgedGeneration = nil
        lastPushed = nil
        lastIncarnation = nil
        if running { scheduleTrackedPush() }
    }

    private func effectivePayload(control: DocumentLifecycleControl) throws -> HostContextPayload {
        let live = Self.payload(state: state, lifecycle: control)
        guard let selectionBinding else { return live }
        try selectionBinding.validate(lifecycle: control)
        return selectionBinding.applyingSelection(to: live)
    }

    private func track() {
        guard running else { return }
        _ = withObservationTracking {
            Self.payload(state: state, lifecycle: engine.documentLifecycleControl())
        } onChange: { [weak self] in
            Task { @MainActor in self?.track() }
        }
        scheduleTrackedPush()
    }

    private func scheduleTrackedPush() {
        needsTrackedPush = true
        guard trackingTask == nil else { return }
        trackingTask = Task { [weak self] in
            guard let self else { return }
            defer { self.trackingTask = nil }
            while self.running, self.needsTrackedPush {
                self.needsTrackedPush = false
                // Capture when the ordered producer submits, rather than retain
                // an older observation across a later explicit flush. One task
                // and one dirty flag coalesce UI changes while Session is busy.
                let control = self.engine.documentLifecycleControl()
                do {
                    let payload = try self.effectivePayload(control: control)
                    _ = try await self.push(payload, control: control, force: false)
                } catch { /* A retired producer cannot acknowledge newer input. */ }
            }
        }
    }

    /// Used before preparing an agent turn. Wait for actual publication of the
    /// latest UI selection; an edit/selection during the wait is captured again.
    func flush() async throws {
        let generation = lifetime.current()
        while true {
            guard !stopped, lifetime.isCurrent(generation) else { throw CancellationError() }
            let control = engine.documentLifecycleControl()
            let payload = try effectivePayload(control: control)
            _ = try await push(payload, control: control, force: true)
            // Include the actual producer task, so an earlier observation cannot
            // publish behind this completed turn-preparation boundary.
            if let trackingTask { await trackingTask.value }
            let current = engine.documentLifecycleControl()
            guard !current.isClosed(), lifetime.isCurrent(generation) else { throw CancellationError() }
            if current.incarnationId() == control.incarnationId(),
               payload == (try effectivePayload(control: current)),
               lastPushed == payload, acknowledgedGeneration == generation { return }
        }
    }

    @discardableResult
    func push(_ payload: HostContextPayload) async throws -> Bool {
        let control = engine.documentLifecycleControl()
        // Explicit callers preserve their legacy payload without a binding.
        // A bound request always gets fresh live revision/view/canvas facts.
        let effective: HostContextPayload
        if selectionBinding == nil { effective = payload }
        else { effective = try effectivePayload(control: control) }
        return try await push(effective, control: control, force: false)
    }

    private func push(_ payload: HostContextPayload, control: DocumentLifecycleControl,
                      force: Bool) async throws -> Bool {
        guard !stopped, !control.isClosed() else { throw CancellationError() }
        let incarnation = control.incarnationId()
        let generation = lifetime.current()
        guard force || payload != lastPushed || incarnation != lastIncarnation
                || acknowledgedGeneration != generation else { return false }
        requestSequence &+= 1
        let sequence = requestSequence
        let lifetime = lifetime
        let engine = engine
        let publish = publish
        let json = try payload.json()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            queue.async {
                do {
                    guard lifetime.isCurrent(generation) else { throw CancellationError() }
                    try publish(engine, control, json, payload.revision)
                    continuation.resume()
                } catch { continuation.resume(throwing: error) }
            }
        }
        guard !stopped, lifetime.isCurrent(generation), !control.isClosed(),
              engine.documentLifecycleControl().incarnationId() == incarnation else {
            throw CancellationError()
        }
        if sequence > acknowledgedSequence {
            acknowledgedSequence = sequence
            lastPushed = payload
            lastIncarnation = incarnation
            acknowledgedGeneration = generation
        }
        return true
    }
}

/// This flag revokes queued UI work only. It is not a document capability or a
/// substitute for the shared engine's final lifecycle/revision check.
private final class HostContextPushLifetime: @unchecked Sendable {
    private let lock = NSLock()
    private var generation: UInt64 = 0
    func current() -> UInt64 { lock.withLock { generation } }
    func advance() { lock.withLock { generation &+= 1 } }
    func isCurrent(_ value: UInt64) -> Bool { lock.withLock { generation == value } }
}
