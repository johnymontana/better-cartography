// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// A trusted native choice for a submission, never model arguments or permission.
enum AgentChatContextSource: Equatable, Sendable {
    case currentSelection
    case noSelection
    case proposalTargets([String])
}

/// Selection is captured before Send clears the draft or awaits preparation.
/// Revision, view and canvas size deliberately do not live in this record: the
/// context producer continues to capture those actual current facts separately.
struct AgentChatSubmissionContext: Equatable, Sendable {
    let requestID: UUID
    let documentID: String
    let incarnation: String
    let source: AgentChatContextSource
    let selectedLayerIDs: [String]
    let selectedFeatureIDs: [HostContextPayload.FeatureRef]
    let selectedLabelIDs: [HostContextPayload.FeatureRef]
    let title: String

    @MainActor
    static func capture(source: AgentChatContextSource, state: DocumentState,
                        lifecycle: DocumentLifecycleControl) throws -> Self {
        guard !lifecycle.isClosed() else { throw CancellationError() }
        let live = HostContextSync.payload(state: state, lifecycle: lifecycle)
        let layers: [String]
        let features: [HostContextPayload.FeatureRef]
        let labels: [HostContextPayload.FeatureRef]
        switch source {
        case .currentSelection:
            layers = live.selectedLayerIDs
            features = live.selectedFeatureIDs
            labels = live.selectedLabelIDs
        case .noSelection:
            layers = []; features = []; labels = []
        case .proposalTargets(let original):
            guard !original.isEmpty, original.allSatisfy({ !$0.isEmpty }),
                  Set(original).count == original.count else {
                throw invalidTargets()
            }
            // No selection/name lookup chooses the targets of Re-prepare.
            layers = original.sorted(); features = []; labels = []
        }
        let title: String
        if source == .noSelection {
            title = "Selection not attached"
        } else {
            var parts: [String] = []
            if layers.count == 1, let id = layers.first {
                parts.append(state.layers.first(where: { $0.id == id })?.name ?? "Original layer unavailable")
            } else if !layers.isEmpty {
                parts.append("\(layers.count) layers")
            }
            if !features.isEmpty { parts.append("\(features.count) selected feature\(features.count == 1 ? "" : "s")") }
            if !labels.isEmpty { parts.append("\(labels.count) selected label\(labels.count == 1 ? "" : "s")") }
            title = parts.isEmpty ? "No selection attached" : parts.joined(separator: " · ")
        }
        return Self(requestID: UUID(), documentID: lifecycle.documentId(),
                    incarnation: lifecycle.incarnationId(), source: source,
                    selectedLayerIDs: layers, selectedFeatureIDs: features,
                    selectedLabelIDs: labels, title: String(title.prefix(160)))
    }

    /// Internal records still cannot move to another document/incarnation or
    /// disguise populated selection arrays as an explicit selection opt-out.
    func validate(lifecycle: DocumentLifecycleControl) throws {
        guard !lifecycle.isClosed(), lifecycle.documentId() == documentID,
              lifecycle.incarnationId() == incarnation else { throw CancellationError() }
        switch source {
        case .currentSelection: break
        case .noSelection:
            guard selectedLayerIDs.isEmpty, selectedFeatureIDs.isEmpty, selectedLabelIDs.isEmpty else {
                throw Self.invalidTargets()
            }
        case .proposalTargets(let original):
            guard !original.isEmpty, original.allSatisfy({ !$0.isEmpty }),
                  Set(original).count == original.count,
                  selectedLayerIDs == original.sorted(),
                  selectedFeatureIDs.isEmpty, selectedLabelIDs.isEmpty else { throw Self.invalidTargets() }
        }
    }

    /// This changes only host selection facts, not the map or its constraints.
    func applyingSelection(to live: HostContextPayload) -> HostContextPayload {
        HostContextPayload(documentID: live.documentID, revision: live.revision,
                           selectedLayerIDs: selectedLayerIDs,
                           selectedFeatureIDs: selectedFeatureIDs,
                           selectedLabelIDs: selectedLabelIDs,
                           viewExtent: live.viewExtent, canvasSize: live.canvasSize)
    }

    private static func invalidTargets() -> NSError {
        NSError(domain: "BetterCartography.AssistantContext", code: 1, userInfo: [
            NSLocalizedDescriptionKey: "The original selection is missing or ambiguous. Clarify the targets before sending."
        ])
    }
}
