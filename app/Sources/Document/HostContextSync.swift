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

/// Keeps the engine's host context equal to the document's selection and
/// view: every change of the observed `DocumentState` fields builds the
/// payload again and pushes it when it differs from the last one pushed.
/// Main actor only; the engine is `Sendable`.
@MainActor
final class HostContextSync {
    private let state: DocumentState
    private let engine: Engine
    private var running = false
    private(set) var lastPushed: HostContextPayload?

    init(state: DocumentState, engine: Engine) {
        self.state = state
        self.engine = engine
    }

    /// The payload for the state as it is now. Ids are sorted, so one
    /// selection always encodes the same way.
    static func payload(state: DocumentState, engine: Engine) -> HostContextPayload {
        let features: [HostContextPayload.FeatureRef] = state.selectedFeatureLayerID.map { layer in
            state.selectedFeatureIDs.sorted().map { .init(layerID: layer, featureID: $0) }
        } ?? []
        let labels: [HostContextPayload.FeatureRef] = state.selectedLabel.map {
            [.init(layerID: $0.layerID, featureID: $0.featureID)]
        } ?? []
        let extent = state.extent
        return HostContextPayload(
            documentID: engine.documentId(),
            revision: UInt64(clamping: state.revision),
            selectedLayerIDs: state.selectedLayerIDs.sorted(),
            selectedFeatureIDs: features,
            selectedLabelIDs: labels,
            viewExtent: .init(minX: extent.minX, minY: extent.minY, maxX: extent.maxX, maxY: extent.maxY),
            canvasSize: [UInt32(clamping: Int(state.canvasSize.width.rounded())),
                         UInt32(clamping: Int(state.canvasSize.height.rounded()))])
    }

    /// Push now and after every observed change, until `stop()`.
    func start() {
        guard !running else { return }
        running = true
        track()
    }

    func stop() {
        running = false
    }

    private func track() {
        guard running else { return }
        let payload = withObservationTracking {
            Self.payload(state: state, engine: engine)
        } onChange: { [weak self] in
            Task { @MainActor in self?.track() }
        }
        push(payload)
    }

    /// Pushes `payload` unless it is the one pushed last; `true` when it
    /// reached the engine. A refusal (another document's id, which only a
    /// race with Save As could cause) is retried on the next change.
    @discardableResult
    func push(_ payload: HostContextPayload) -> Bool {
        guard payload != lastPushed else { return false }
        do {
            try engine.setHostContext(json: payload.json())
            lastPushed = payload
            return true
        } catch {
            return false
        }
    }
}
