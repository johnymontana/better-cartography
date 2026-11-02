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

    /// Characters selected in a text node (#911): `[start, end)` in
    /// Unicode scalar values, as the engine counts them.
    struct TextRange: Codable, Equatable, Sendable {
        let artID: String
        let start: Int
        let end: Int

        enum CodingKeys: String, CodingKey {
            case artID = "art_id", start, end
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
    /// The page items selected on the Layout canvas (#849); the engine
    /// reads an absent key as none.
    let selectedArtIDs: [String]
    /// The page the Layout workspace shows (#911); `nil` elsewhere, and
    /// then not written.
    let activePageID: String?
    /// Selected characters in committed page text (#864, #911). Omitted
    /// while editing newer draft content or composing marked text.
    let selectedTextRange: TextRange?
    let viewExtent: Extent
    /// `[width, height]` in points.
    let canvasSize: [UInt32]

    enum CodingKeys: String, CodingKey {
        case documentID = "document_id"
        case revision
        case selectedLayerIDs = "selected_layer_ids"
        case selectedFeatureIDs = "selected_feature_ids"
        case selectedLabelIDs = "selected_label_ids"
        case selectedArtIDs = "selected_art_ids"
        case activePageID = "active_page_id"
        case selectedTextRange = "selected_text_range"
        case viewExtent = "view_extent"
        case canvasSize = "canvas_size"
    }

    /// The same live facts with no attached selection: the composer's
    /// removable chip (#507) opts a request out without touching the map's
    /// actual selection. The page shown is a view fact and stays; a text
    /// range is a selection and goes (#911).
    func withoutSelection() -> HostContextPayload {
        HostContextPayload(documentID: documentID, revision: revision, selectedLayerIDs: [],
                           selectedFeatureIDs: [], selectedLabelIDs: [], selectedArtIDs: [],
                           activePageID: activePageID, selectedTextRange: nil,
                           viewExtent: viewExtent, canvasSize: canvasSize)
    }

    init(documentID: String, revision: UInt64, selectedLayerIDs: [String], selectedFeatureIDs: [FeatureRef],
         selectedLabelIDs: [FeatureRef], selectedArtIDs: [String], activePageID: String? = nil,
         selectedTextRange: TextRange? = nil, viewExtent: Extent, canvasSize: [UInt32]) {
        self.documentID = documentID
        self.revision = revision
        self.selectedLayerIDs = selectedLayerIDs
        self.selectedFeatureIDs = selectedFeatureIDs
        self.selectedLabelIDs = selectedLabelIDs
        self.selectedArtIDs = selectedArtIDs
        self.activePageID = activePageID
        self.selectedTextRange = selectedTextRange
        self.viewExtent = viewExtent
        self.canvasSize = canvasSize
    }

    /// The engine writes `selected_art_ids`, `active_page_id` and
    /// `selected_text_range` only when they are set.
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        documentID = try c.decode(String.self, forKey: .documentID)
        revision = try c.decode(UInt64.self, forKey: .revision)
        selectedLayerIDs = try c.decode([String].self, forKey: .selectedLayerIDs)
        selectedFeatureIDs = try c.decode([FeatureRef].self, forKey: .selectedFeatureIDs)
        selectedLabelIDs = try c.decode([FeatureRef].self, forKey: .selectedLabelIDs)
        selectedArtIDs = try c.decodeIfPresent([String].self, forKey: .selectedArtIDs) ?? []
        activePageID = try c.decodeIfPresent(String.self, forKey: .activePageID)
        selectedTextRange = try c.decodeIfPresent(TextRange.self, forKey: .selectedTextRange)
        viewExtent = try c.decode(Extent.self, forKey: .viewExtent)
        canvasSize = try c.decode([UInt32].self, forKey: .canvasSize)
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
    private(set) var lastPushed: HostContextPayload?
    /// Set by `flush(attachSelection: false)` and kept until the next request
    /// attaches the selection, so the tracked producer cannot republish the
    /// user's selection mid-run (a run's own edit or a pan bumps the payload).
    private(set) var selectionDetached = false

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
            selectedArtIDs: state.selectedArtIDs,
            activePageID: state.activePageID,
            selectedTextRange: state.selectedTextRange,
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
        lifetime.advance()
    }

    private func track() {
        guard running else { return }
        _ = withObservationTracking {
            Self.payload(state: state, lifecycle: engine.documentLifecycleControl())
        } onChange: { [weak self] in
            Task { @MainActor in self?.track() }
        }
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
                let payload = self.published(Self.payload(state: self.state, lifecycle: control))
                _ = try? await self.push(payload, control: control, force: false)
            }
        }
    }

    /// Used before preparing an agent turn. Wait for actual publication of the
    /// latest UI selection; an edit/selection during the wait is captured again.
    /// `attachSelection: false` publishes the live revision/view with empty
    /// selection arrays, and keeps doing so for later tracked pushes until a
    /// request attaches the selection; the document's own selection never changes.
    func flush(attachSelection: Bool = true) async throws {
        selectionDetached = !attachSelection
        func expected(_ control: DocumentLifecycleControl) -> HostContextPayload {
            published(Self.payload(state: state, lifecycle: control))
        }
        while true {
            let control = engine.documentLifecycleControl()
            let payload = expected(control)
            _ = try await push(payload, control: control, force: true)
            // Include the actual producer task, so an earlier observation cannot
            // publish behind this completed turn-preparation boundary.
            if let trackingTask { await trackingTask.value }
            let current = engine.documentLifecycleControl()
            guard !current.isClosed() else { throw CancellationError() }
            if current.incarnationId() == control.incarnationId(),
               payload == expected(current),
               lastPushed == payload { return }
        }
    }

    /// The agent's own `host.selection.set` is not the user's selection: once it
    /// sets one, later tracked pushes publish the live selection again.
    func agentSetSelection() { selectionDetached = false }

    private func published(_ live: HostContextPayload) -> HostContextPayload {
        selectionDetached ? live.withoutSelection() : live
    }

    @discardableResult
    func push(_ payload: HostContextPayload) async throws -> Bool {
        try await push(payload, control: engine.documentLifecycleControl(), force: false)
    }

    private func push(_ payload: HostContextPayload, control: DocumentLifecycleControl,
                      force: Bool) async throws -> Bool {
        guard !stopped, !control.isClosed() else { throw CancellationError() }
        let incarnation = control.incarnationId()
        guard force || payload != lastPushed || incarnation != lastIncarnation else { return false }
        requestSequence &+= 1
        let sequence = requestSequence
        let generation = lifetime.current()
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
