// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The selection owns the path. No independent frame or mode selection is saved.
struct StudioFramePath: Equatable {
    let id: String
    let page: String
    let name: String
    let editing: Bool

    var titles: [String] { [page, name] + (editing ? ["Map Contents"] : []) }
}

extension LayoutWorkspaceModel {
    var studioFramePath: StudioFramePath? {
        guard let page = selectedPage, let item = selectedFrameItem else { return nil }
        return StudioFramePath(id: item.id, page: page.name,
                               name: item.name.isEmpty ? "Map Frame" : item.name,
                               editing: activeFrameContents?.frameID == item.id)
    }

    /// A field can resign after a selection change. Never retarget its draft.
    func commitContentsScale(_ id: String, text: String) -> Bool {
        guard let current = activeFrameContents, current.frameID == id,
              current.gesture == nil, frameAnchorEditor == nil else { return false }
        let accepted = commitFrameScale(id, text: text)
        refreshFrameContents()
        return accepted
    }
}

/// Sits to the right of the Page menu. Give both directions a named destination.
@MainActor
struct StudioFramePathView: View {
    @Bindable var model: LayoutWorkspaceModel
    let path: StudioFramePath

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "chevron.right").foregroundStyle(.tertiary).accessibilityHidden(true)
            Label(path.name, systemImage: "map")
                .lineLimit(1).truncationMode(.middle).frame(minWidth: 64)
                .accessibilityLabel(path.titles.joined(separator: ", "))
                .help(path.titles.joined(separator: " › "))
            if path.editing {
                Image(systemName: "chevron.right").foregroundStyle(.tertiary).accessibilityHidden(true)
                Text("Map Contents").fontWeight(.medium).foregroundStyle(.tint).fixedSize()
                    .accessibilityHidden(true)
            }
            Button(path.editing ? "Done" : "Edit Map Contents") {
                if model.toggleFrameContents() { model.focusPageCanvas?() }
            }
            .fixedSize()
            .disabled(!model.canEditMapContents || !model.canSwitchSheet || model.activeFrameContents?.gesture != nil)
            .help(path.editing ? "Return to the frame (Escape)" : "Pan or zoom the map inside this frame (Return)")
            .accessibilityIdentifier("StudioEditMapContents")
        }
    }
}

/// Replaces the page tools at the same height, leaving paper and pointer coordinates fixed.
@MainActor
struct StudioFrameBar: View {
    @Bindable var model: LayoutWorkspaceModel
    let contents: LayoutFrameContents
    @State private var scaleError: String?

    var body: some View {
        HStack(spacing: 10) {
            Picker("Frame contents tool", selection: Binding(
                get: { model.activeFrameAnchorEditor != nil },
                set: { active in
                    if active { model.beginFrameAnchorEditing() } else { model.endFrameAnchorEditing() }
                    model.focusPageCanvas?()
                }
            )) {
                Text("Pan Map").tag(false)
                Text("Edit Feature Anchors").tag(true)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            .disabled(contents.gesture != nil || !model.canSwitchSheet)
            if model.activeFrameAnchorEditor == nil {
                Divider().frame(height: 18)
                Text("1 ∶").foregroundStyle(.secondary).accessibilityHidden(true)
                LayoutCommitField(text: LayoutFrameRecord.formatDenominator(contents.scaleDenominator),
                                  accessibilityName: "Map contents scale denominator",
                                  commit: { text in
                                      let accepted = model.commitContentsScale(contents.frameID, text: text)
                                      scaleError = accepted ? nil : (model.errorMessage ?? "Finish the current gesture first.")
                                      return accepted
                                  },
                                  onEnd: { scaleError = nil },
                                  onKeyboardExit: {
                                      scaleError = nil
                                      model.clearError()
                                      model.focusPageCanvas?()
                                  },
                                  retainRejectedDraft: true, session: model.session)
                    .id(contents.frameID)
                    .disabled(contents.gesture != nil)
                    .frame(width: 122)
                if let error = scaleError {
                    Label("Check scale (1 ∶ N)", systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red).help(error)
                        .accessibilityValue(error)
                        .fixedSize()
                } else {
                    ViewThatFits(in: .horizontal) {
                        Text(contents.readout ?? "Drag to pan · Pinch to zoom · Esc to return").fixedSize()
                        Text(contents.readout == nil ? "Esc to return" : contents.crs).fixedSize()
                        Color.clear.frame(width: 0)
                    }
                    .font(.callout).foregroundStyle(.secondary).monospacedDigit()
                    .help(contents.readout ?? LayoutWorkspaceModel.frameContentsBadge(contents.name))
                }
            }
        }
        .controlSize(.small)
    }
}
