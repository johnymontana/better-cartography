// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The frame inspector's Frame Overrides (#859; board 19, callout 3): one
/// row per layer in the layer tree's order, a "<layer>" toggle for whether
/// the frame shows it and a "<layer> labels" toggle where the layer places
/// labels, each change one engine undo step ("Hide Peaks in Frame"). An
/// overridden row is marked; the shared layers, the map view and other
/// frames never change. Board 19's Graticule row is not here (no graticule
/// layer yet), and nor is the locator's extent indicator (#378).
@MainActor
struct FrameOverridesSection: View {
    @Bindable var model: LayoutWorkspaceModel
    let frame: LayoutFrameRecord

    var body: some View {
        let overrides = model.frameOverrides(frame.id)
        Section {
            if let overrides, !overrides.layers.isEmpty {
                ForEach(overrides.layers) { row in
                    layerToggle(row)
                    if row.labelsAvailable { labelsToggle(row) }
                }
            } else {
                Text("The project has no layers to override.").font(.callout).foregroundStyle(.secondary)
            }
            if let missing = overrides?.missingLayers.count, missing > 0 {
                Label("\(missing) override\(missing == 1 ? "" : "s") of removed layers; it is skipped when the frame is drawn.",
                      systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.secondary)
            }
        } header: {
            Text("Frame Overrides")
        } footer: {
            Text("Explicit per-frame exceptions to the shared layers, listed here and undoable. Other frames and the map are unchanged.")
                .font(.caption)
        }
        .disabled(frame.locked)
    }

    private func layerToggle(_ row: LayoutFrameOverrideRow) -> some View {
        Toggle(isOn: Binding(get: { row.frameVisible }, set: { on in
            model.setFrameOverride(frame.id, layer: row, visible: on)
        })) {
            title(row.name, row: row)
        }
        .accessibilityLabel("Show \(row.name) in this frame")
        .accessibilityValue(row.overridden ? "overridden" : "as shared")
        .help(row.sharedVisible ? "Shown in the shared layers" : "Hidden in the shared layers")
    }

    private func labelsToggle(_ row: LayoutFrameOverrideRow) -> some View {
        Toggle(isOn: Binding(get: { row.frameLabels }, set: { on in
            model.setFrameOverride(frame.id, layer: row, labels: on)
        })) {
            title("\(row.name) labels", row: row)
        }
        .accessibilityLabel("Show \(row.name) labels in this frame")
    }

    private func title(_ text: String, row: LayoutFrameOverrideRow) -> some View {
        HStack(spacing: 4) {
            Text(text)
            if row.overridden {
                Text("override").font(.caption2).foregroundStyle(.secondary)
                    .accessibilityHidden(true)
            }
        }
        .padding(.leading, CGFloat(row.depth) * 12)
    }
}
