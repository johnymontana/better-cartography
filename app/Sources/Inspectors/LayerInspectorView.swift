// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Opacity, blend mode, scale range and lock of the selected layer, shown
/// under the layer list. Each committed change is one engine call and one
/// undo step; a locked layer (or one in a locked group) only unlocks.
struct LayerInspectorView: View {
    let state: DocumentState
    let document: MapDocument

    var body: some View {
        if let id = state.selectedLayerID,
           let layer = state.layers.first(where: { $0.id == id }) {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                LayerPropertiesEditor(layer: layer, locked: state.isLocked(id), document: document)
                    .id(id)
                    .padding(12)
            }
        }
    }
}

/// The blend mode names the engine takes, and their menu titles.
enum BlendModes {
    static let all: [String] = blendModes()

    /// `soft_light` → “Soft Light”.
    static func title(_ name: String) -> String {
        name.split(separator: "_").map { $0.capitalized }.joined(separator: " ")
    }
}

private struct LayerPropertiesEditor: View {
    let layer: LayerSummary
    /// Locked itself or by a group it is in.
    let locked: Bool
    let document: MapDocument

    /// Percent, while the slider moves; committed when it is released.
    @State private var opacity: Double
    @State private var minScale: Double?
    @State private var maxScale: Double?
    @FocusState private var focusedScale: ScaleEnd?

    private enum ScaleEnd: Hashable {
        case zoomedIn, zoomedOut
    }

    init(layer: LayerSummary, locked: Bool, document: MapDocument) {
        self.layer = layer
        self.locked = locked
        self.document = document
        _opacity = State(initialValue: Double(layer.opacity) * 100)
        _minScale = State(initialValue: layer.minScale)
        _maxScale = State(initialValue: layer.maxScale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Layer").font(.headline)
                Spacer()
                Toggle(isOn: lockedBinding) {
                    Label(layer.locked ? "Locked" : "Lock", systemImage: layer.locked ? "lock.fill" : "lock.open")
                }
                .toggleStyle(.button)
                .help(layer.locked
                      ? "Unlock to edit, move or remove the layer"
                      : "Lock the layer: it can then only be shown, hidden and unlocked")
            }
            Group {
                LabeledContent("Opacity") {
                    HStack(spacing: 6) {
                        Slider(value: $opacity, in: 0...100) { editing in
                            if !editing { commitOpacity() }
                        }
                        Text("\(Int(opacity.rounded())) %")
                            .monospacedDigit()
                            .frame(width: 44, alignment: .trailing)
                    }
                }
                Picker("Blend", selection: blendBinding) {
                    ForEach(BlendModes.all, id: \.self) { name in
                        Text(BlendModes.title(name)).tag(name)
                    }
                }
                // Label above the fields: beside them, the two scale fields
                // leave it a few points at the sidebar's default width.
                VStack(alignment: .leading, spacing: 4) {
                    Text("Hide beyond")
                    HStack(spacing: 4) {
                        scaleField("Zoomed in", value: $minScale, end: .zoomedIn)
                        Text("–").foregroundStyle(.secondary)
                        scaleField("Zoomed out", value: $maxScale, end: .zoomedOut)
                    }
                }
                .help("Draw the layer only between these scales (1 : N); leave a field empty for no limit")
            }
            .disabled(locked)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Undo, redo and the context menu change the layer behind the editor.
        .onChange(of: layer.opacity) { _, value in opacity = Double(value) * 100 }
        .onChange(of: layer.minScale) { _, value in minScale = value }
        .onChange(of: layer.maxScale) { _, value in maxScale = value }
        // Leaving a scale field commits the range, like Return does; a turn
        // later, once the field has written its value to the binding.
        .onChange(of: focusedScale) { old, _ in
            if old != nil { Task { commitScaleRange() } }
        }
    }

    private func scaleField(_ title: String, value: Binding<Double?>, end: ScaleEnd) -> some View {
        HStack(spacing: 2) {
            Text("1 :").foregroundStyle(.secondary)
            TextField(title, value: value, format: .number.grouping(.never), prompt: Text("any"))
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                .frame(minWidth: 48, maxWidth: 84)
                .focused($focusedScale, equals: end)
                .onSubmit(commitScaleRange)
                .help(title)
                .accessibilityLabel("Hide beyond, \(title.lowercased())")
        }
    }

    private var lockedBinding: Binding<Bool> {
        Binding(get: { layer.locked }, set: { lock in
            document.performEngineEdit(lock ? "Lock Layer" : "Unlock Layer") { engine in
                try engine.setLayerLocked(id: layer.id, locked: lock)
            }
        })
    }

    private var blendBinding: Binding<String> {
        Binding(get: { layer.blend }, set: { blend in
            document.performEngineEdit("Change Blend Mode") { engine in
                try engine.setLayerBlend(id: layer.id, blend: blend)
            }
        })
    }

    /// One engine call when the slider is released: one undo step per drag.
    private func commitOpacity() {
        let value = Float((opacity / 100).clamped(to: 0...1))
        let changed = document.performEngineEdit("Change Opacity") { engine in
            try engine.setLayerOpacity(id: layer.id, opacity: value)
        }
        if !changed { opacity = Double(layer.opacity) * 100 }
    }

    /// Send both ends of the range; an invalid range (e.g. the zoomed-in end
    /// above the zoomed-out one) is reported and the fields go back to the
    /// layer's range.
    private func commitScaleRange() {
        guard minScale != layer.minScale || maxScale != layer.maxScale else { return }
        let (min, max) = (minScale, maxScale)
        let changed = document.performEngineEdit("Change Scale Range") { engine in
            try engine.setLayerScaleRange(id: layer.id, minScale: min, maxScale: max)
        }
        if !changed {
            minScale = layer.minScale
            maxScale = layer.maxScale
        }
    }
}

private extension Double {
    func clamped(to range: ClosedRange<Double>) -> Double {
        Swift.min(Swift.max(self, range.lowerBound), range.upperBound)
    }
}
