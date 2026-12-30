// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// Presentation owns no draft text or Undo. Existing field owners retain both.
@MainActor @Observable
final class InspectorPresentationContext {
    weak var document: MapDocument?
    // Save As adopts a new file identity but shares native editing history.
    // A read/revert creates a distinct history even for identical project IDs.
    private var history: DocumentLifecycleControl
    var editorID: String { history.incarnationId() }
    func acceptsEditor(_ id: String?) -> Bool {
        guard let document, id == editorID else { return false }
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.sharesHistoryWith(other: history)
    }
    #if CARTO_MAC_UI_SMOKE
    var smokeAppearance: CartoAccessibilityPreviewOptions?
    #endif
    var isPresented = true
    private var pendingFields: Set<UUID> = []
    private var initialLoadClaimed = false
    var hasPendingFields: Bool { !pendingFields.isEmpty }
    // A rejected style retains its owner and Discard action even if
    // Undo temporarily removes the selected raster.
    var pendingRasterID: String?
    private(set) var pendingLayerID: String?
    func setPending(_ id: UUID, _ pending: Bool) {
        if pending {
            if pendingFields.isEmpty { pendingLayerID = document?.state.selectedLayerID }
            pendingFields.insert(id)
        } else {
            pendingFields.remove(id)
            if pendingFields.isEmpty { pendingLayerID = nil }
        }
    }
    func claimInitialLoad() -> Bool {
        guard !initialLoadClaimed else { return false }; initialLoadClaimed = true; return true
    }
    private(set) var moving = false
    var suppressesImplicitCommit: Bool { moving || !isPresented }
    var dismissFocus: (() -> Void)?

    init(document: MapDocument) {
        self.document = document
        history = document.engine.documentLifecycleControl()
    }
    func refreshBinding() {
        guard let document else { return }
        let current = document.engine.documentLifecycleControl()
        guard !current.sharesHistoryWith(other: history) else { return }
        // Read/replacement explicitly retires drafts. Identical formatted values
        // must not leave the prior incarnation's raw text or typing Undo visible.
        pendingFields.removeAll(); pendingLayerID = nil; pendingRasterID = nil; history = current
    }
    func withoutImplicitCommit(_ body: () -> Void) {
        moving = true
        body()
        // SwiftUI focus callbacks may arrive after AppKit has resigned focus.
        Task { @MainActor [weak self] in await Task.yield(); self?.moving = false }
    }
}

extension EnvironmentValues {
    @Entry var inspectorPresentationContext: InspectorPresentationContext?
}

struct InspectorDraftError: LocalizedError {
    let title: String
    var errorDescription: String? { "Correct the unfinished \(title) value in the inspector before saving." }
}

/// A raw number uses the same text owner and document command as other fields.
/// Keeping the string until validation also retains an unparseable value.
struct InspectorNumberField: View {
    let title: String
    @Binding var value: Double
    var onCommit: () -> Void = {}
    var body: some View {
        CommitTextField(title: title, text: SQLLiteral.number(value), validate: { Double($0)?.isFinite == true }) { text in
            guard let number = Double(text), number.isFinite else { return false }
            value = number; onCommit(); return true
        }
    }
}

struct InspectorOptionalNumberField: View {
    let title: String
    @Binding var value: Double?
    var prompt = "any"
    var onCommit: () -> Void = {}
    var body: some View {
        CommitTextField(title: title, text: value.map(SQLLiteral.number) ?? "", prompt: prompt,
                        validate: { $0.isEmpty || Double($0)?.isFinite == true }) { text in
            guard text.isEmpty || Double(text)?.isFinite == true else { return false }
            value = text.isEmpty ? nil : Double(text); onCommit(); return true
        }
    }
}
