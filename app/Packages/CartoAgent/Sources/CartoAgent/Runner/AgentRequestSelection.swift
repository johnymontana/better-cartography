// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Optional extra restriction for a host-attached request. It cannot grant
/// rights. The engine still owns policy, idempotency and commit admission.
public final class AgentRequestSelection: Sendable {
    private struct State: Sendable {
        var current = true
        var revoke: (@Sendable () -> Void)?
    }
    private let state = Mutex(State())
    private let layers: Set<String>
    private let page: String?
    private let artwork: Set<String>
    private let features: Set<Int64>

    public init(layers: Set<String>, page: String?, artwork: Set<String>, features: Set<Int64>) {
        self.layers = layers
        self.page = page
        self.artwork = artwork
        self.features = features
    }

    public func invalidate() {
        let revoke = state.withLock { state in
            state.current = false
            defer { state.revoke = nil }
            return state.revoke
        }
        revoke?()
    }

    public var isCurrent: Bool { state.withLock { $0.current } }

    func onInvalidation(_ revoke: @escaping @Sendable () -> Void) {
        let current = state.withLock { state in
            if state.current { state.revoke = revoke }
            return state.current
        }
        if !current { revoke() }
    }

    /// Consult normalized capability arguments, including the two alternatives
    /// of a proposal. Names in generated prose can never resolve an ID.
    public func allows(_ arguments: JSONValue) -> Bool {
        guard isCurrent else { return false }
        return checks(arguments)
    }

    private func checks(_ value: JSONValue) -> Bool {
        switch value {
        case .array(let values): return values.allSatisfy { checks($0) }
        case .object(let fields):
            for (key, child) in fields {
                if child == .null { continue }
                let values = child.arrayValue ?? [child]
                switch key {
                case "layer_id", "layer_ids", "target_layer_id", "target_layer_ids":
                    if !layers.isEmpty || !artwork.isEmpty || page != nil {
                        guard values.allSatisfy({ $0.stringValue.map(layers.contains) == true }) else { return false }
                    }
                case "page_id", "page_ids":
                    if let page, !values.allSatisfy({ $0.stringValue == page }) { return false }
                case "art_id", "art_ids", "main_art_id", "target_art_id", "item_id", "item_ids", "frame_id", "frame_ids", "object_id", "object_ids":
                    if !artwork.isEmpty, !values.allSatisfy({ $0.stringValue.map(artwork.contains) == true }) { return false }
                case "feature_id", "feature_ids":
                    if !features.isEmpty {
                        for item in values {
                            guard case .integer(let id) = item, features.contains(id) else { return false }
                        }
                    }
                default: if !checks(child) { return false }
                }
            }
            return true
        default: return true
        }
    }
}
