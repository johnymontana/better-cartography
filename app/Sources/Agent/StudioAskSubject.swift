// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import Observation
import CartoEngine
import Foundation

/// A readable description of the host selection at Ask time. A title is
/// never an identifier. Viewport movement alone does not change the subject.
struct StudioAskSubject: Equatable {
    let incarnation: String
    let payload: HostContextPayload
    let title: String
    let valid: Bool
    private let names: [String: String]

    @MainActor init(document: MapDocument, layout: LayoutWorkspaceModel?) {
        let state = document.state
        let control = document.engine.documentLifecycleControl()
        incarnation = control.incarnationId()
        let snapshot = HostContextSync.payload(state: state, lifecycle: control)
        payload = snapshot
        var resolved = !control.isClosed()
        var parts: [String] = []
        if let layout {
            names = layout.pageItems.reduce(into: [:]) { $0[$1.id] = $1.name }
            if let page = layout.selectedPage {
                parts.append(page.name)
                if page.id != snapshot.activePageID || layout.pageSnapshotOwner?.incarnationId() != incarnation ||
                    layout.pageSnapshotRevision != snapshot.revision { resolved = false }
                let items = layout.selection.items
                if Set(items.map(\.id)) != Set(snapshot.selectedArtIDs) { resolved = false }
                if items.count == 1, let item = items.first {
                    parts.append(item.name)
                    if item.locked { parts.append("Locked") }
                } else if items.count > 1 { parts.append("\(items.count) page items") }
                if let range = snapshot.selectedTextRange, range.end > range.start {
                    if let draft = layout.textDraft, draft.artID == range.artID {
                        let count = Range(draft.selectedUTF16, in: draft.content).map { draft.content[$0].count } ?? 0
                        parts.append(count == 1 ? "1 selected character" : "\(count) selected characters")
                    }
                }
            } else {
                parts.append("Layout")
                if snapshot.activePageID != nil || !snapshot.selectedArtIDs.isEmpty { resolved = false }
            }
        } else {
            names = state.layers.reduce(into: [:]) { $0[$1.id] = $1.name }
            if snapshot.activePageID != nil { resolved = false }
            let ids = Set(snapshot.selectedLayerIDs)
            let layers = state.layers.filter { ids.contains($0.id) }
            if layers.count != ids.count { resolved = false }
            if layers.count == 1, let layer = layers.first { parts.append(layer.name) }
            else if layers.count > 1 { parts.append("\(layers.count) layers") }
            let count = snapshot.selectedFeatureIDs.count
            if count > 0 { parts.append(count == 1 ? "1 feature" : "\(count) features") }
            if !snapshot.selectedLabelIDs.isEmpty { parts.append("1 label") }
            if parts.isEmpty { parts.append("Map") }
        }
        title = String(parts.joined(separator: " · ").prefix(160))
        valid = resolved
    }

    @MainActor func matches(_ document: MapDocument) -> Bool {
        let control = document.engine.documentLifecycleControl()
        guard valid, !control.isClosed(), control.incarnationId() == incarnation else { return false }
        let live = HostContextSync.payload(state: document.state, lifecycle: control)
        return live.documentID == payload.documentID && live.revision == payload.revision &&
            live.activePageID == payload.activePageID &&
            live.selectedArtIDs == payload.selectedArtIDs && live.selectedTextRange == payload.selectedTextRange &&
            live.selectedLayerIDs == payload.selectedLayerIDs && live.selectedFeatureIDs == payload.selectedFeatureIDs &&
            live.selectedLabelIDs == payload.selectedLabelIDs
    }

    /// Text can only raise a warning. Even a matching name gives no authority.
    /// Conservatively flag competing identities in selection claims.
    /// Structured proposals always undergo a separate, exact ID comparison.
    func conflictingName(in text: String) -> String? {
        let selected = payload.activePageID == nil ? payload.selectedLayerIDs : payload.selectedArtIDs
        guard !selected.isEmpty, !text.isEmpty else { return nil }
        let expected = Set(selected.compactMap { names[$0]?.lowercased() })
        let words = text.lowercased()
        func mentions(_ name: String) -> Bool {
            let term = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !term.isEmpty, words.contains(term) else { return false }
            let escaped = NSRegularExpression.escapedPattern(for: term)
            return words.range(of: #"(?<![\p{L}\p{N}])"# + escaped + #"(?![\p{L}\p{N}])"#,
                               options: .regularExpression) != nil
        }
        let looksLikeSelection = ["selected", "selection", "active layer", "target"].contains { words.contains($0) }
        guard looksLikeSelection || !expected.contains(where: { mentions($0) }) else { return nil }
        return names.values.first { !expected.contains($0.lowercased()) && mentions($0) }
    }

    func boundary() -> AgentRequestSelection {
        let features = payload.selectedFeatureIDs + payload.selectedLabelIDs
        let layers = payload.activePageID == nil ? Set(payload.selectedLayerIDs + features.map(\.layerID)) : []
        return AgentRequestSelection(layers: layers, page: payload.activePageID,
                                     artwork: Set(payload.selectedArtIDs), features: Set(features.map(\.featureID)))
    }

    /// Revoke synchronously at will-change, before HostContextSync can
    /// republish a new selection. Never take the engine lock on this path.
    @MainActor func track(_ state: DocumentState, for selection: AgentRequestSelection) {
        withObservationTracking {
            _ = state.activePageID
            _ = state.selectedArtIDs
            _ = state.selectedTextRange
            _ = state.selectedLayerIDs
            _ = state.selectedFeatureLayerID
            _ = state.selectedFeatureIDs
            _ = state.selectedLabel
        } onChange: { [weak selection] in selection?.invalidate() }
    }

    var targets: [String]? {
        if let page = payload.activePageID {
            return payload.selectedArtIDs.isEmpty ? ["setup:" + page] : payload.selectedArtIDs.map { "art:" + $0 }
        }
        return payload.selectedLayerIDs.isEmpty ? nil : payload.selectedLayerIDs
    }
}

extension MapDocument {
    /// Never route a retained context menu into another document.
    @MainActor func askInCurrentEditor() {
        guard let host = NSApp.keyWindow?.windowController as? MapWindowController,
              (host.document as? MapDocument) === self else { return }
        host.askAssistant(nil)
    }
}
