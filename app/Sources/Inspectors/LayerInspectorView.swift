// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Opacity, blend mode, scale range, lock and protection from the assistant
/// of the selected layer, shown under the layer list. Each committed change
/// is one engine call and one undo step; a locked layer (or one in a locked
/// group) only unlocks. Protection (#508) never disables an edit: the user
/// edits a protected layer; the assistant asks first.
struct LayerInspectorView: View {
    let state: DocumentState
    let document: MapDocument
    var selectedLayerID: String?

    var body: some View {
        if let id = selectedLayerID ?? state.selectedLayerID,
           let layer = state.layers.first(where: { $0.id == id }) {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                LayerPropertiesEditor(layer: layer, locked: state.isLocked(id),
                                      protectedFromAssistant: state.isProtectedFromAssistant(id),
                                      document: document)
                    .id(id)
                    .padding(12)
            }
        } else if state.selectedLayerIDs.count > 1 {
            StudioLayerSelection(layers: state.layers.filter { state.selectedLayerIDs.contains($0.id) }, state: state)
        } else {
            ContentUnavailableView("No layer selected", systemImage: "square.3.layers.3d",
                                   description: Text("Choose a layer in Layers to see its style."))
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
    /// Protected from the assistant itself or by a group it is in.
    let protectedFromAssistant: Bool
    let document: MapDocument

    /// Percent, while the slider moves; committed when it is released.
    @State private var documentLocked = false
    @State private var opacity: Double
    @State private var minScale: Double?
    @State private var maxScale: Double?

    private enum ScaleEnd: Hashable {
        case zoomedIn, zoomedOut
    }

    init(layer: LayerSummary, locked: Bool, protectedFromAssistant: Bool = false, document: MapDocument) {
        self.layer = layer
        self.locked = locked
        self.protectedFromAssistant = protectedFromAssistant
        self.document = document
        _opacity = State(initialValue: Self.percent(layer.opacity))
        _minScale = State(initialValue: layer.minScale)
        _maxScale = State(initialValue: layer.maxScale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                StudioHeading(layer.name, isTarget: true)
                Spacer(minLength: 2)
                Toggle(isOn: lockedBinding) {
                    Label(layer.locked ? "Locked" : "Lock", systemImage: layer.locked ? "lock.fill" : "lock.open")
                }
                .toggleStyle(.button)
                .help(layer.locked
                      ? "Unlock to edit, move or remove the layer"
                      : "Lock the layer: it can then only be shown, hidden and unlocked")
                ViewThatFits(in: .horizontal) {
                    protectionToggle.labelStyle(.titleAndIcon)
                    protectionToggle.labelStyle(.iconOnly)
                }
            }
            if let table = document.state.tableSummary, table.layerID == layer.id,
               table.filtered || document.state.selectedFeatureLayerID == layer.id {
                VStack(alignment: .leading, spacing: 2) {
                    Text(table.counts).monospacedDigit()
                    Text("Layer properties affect the whole layer.").foregroundStyle(.secondary)
                }.font(.caption).accessibilityElement(children: .combine)
            }
            if locked {
                Label(layer.locked ? "Locked for editing" : "Locked by its group", systemImage: "lock.fill")
                    .font(.callout).foregroundStyle(.secondary)
            }
            // Outside the locked group: protection is a permission, not an
            // edit, and Allow works on a locked layer too.
            if protectedFromAssistant {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "hand.raised.fill").foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    Text(layer.assistantProtected
                         ? "Protected. The assistant asks before making changes."
                         : "Protected by its group. The assistant asks before making changes.")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button("Allow") { setProtected(false) }
                        .controlSize(.small)
                        .disabled(!layer.assistantProtected)
                        .help(layer.assistantProtected
                              ? "Allow assistant changes to this layer"
                              : "Allow assistant changes on the protected group")
                }
                .accessibilityElement(children: .combine)
            }
            Group {
                LabeledContent("Opacity") {
                    HStack(spacing: 6) {
                        Slider(value: $opacity, in: 0...100) { editing in
                            if !editing { commitOpacity() }
                        }
                        if layer.kind == "raster" {
                            CommitTextField(title: "Opacity percent", text: SQLLiteral.number(opacity),
                                            validate: { text in
                                                guard let value = Double(text) else { return false }
                                                return (0...100).contains(value)
                                            }, invalidMessage: "Enter 0–100%.") { text in
                                guard let number = Double(text), (0...100).contains(number),
                                      !document.isLocked, !document.state.isLocked(layer.id) else { return false }
                                return setOpacity(number)
                            }
                            .multilineTextAlignment(.trailing).frame(minWidth: 50, maxWidth: 80)
                            Text("%").foregroundStyle(.secondary)
                        } else {
                            Text("\(Int(opacity.rounded())) %")
                                .monospacedDigit()
                                .frame(width: 44, alignment: .trailing)
                        }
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
            .disabled(locked || documentLocked)
        }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { documentLocked = $0 }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Undo, redo and the context menu change the layer behind the editor.
        .onChange(of: layer.opacity) { _, value in opacity = Self.percent(value) }
        .onChange(of: layer.minScale) { _, value in minScale = value }
        .onChange(of: layer.maxScale) { _, value in maxScale = value }
    }

    private func scaleField(_ title: String, value: Binding<Double?>, end: ScaleEnd) -> some View {
        HStack(spacing: 2) {
            Text("1 :").foregroundStyle(.secondary)
            InspectorOptionalNumberField(title: title, value: value, onCommit: commitScaleRange)
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                .frame(minWidth: 48, maxWidth: 84)
                .help(title)
                .accessibilityLabel("Hide beyond, \(title.lowercased())")
        }
    }

    private var protectionToggle: some View {
        Toggle(isOn: Binding(get: { layer.assistantProtected }, set: setProtected)) {
            Label(layer.assistantProtected ? "Protected from Assistant" : "Protect from Assistant",
                  systemImage: layer.assistantProtected ? "hand.raised.fill" : "hand.raised")
        }
        .toggleStyle(.button)
        .help(layer.assistantProtected
              ? "Allow the assistant to change this layer without asking"
              : "Protect from the assistant: it asks before changing this layer; your own edits are unaffected")
    }

    private func setProtected(_ protect: Bool) {
        document.performEngineEdit(protect ? "Protect Layer from Assistant" : "Allow Assistant Changes") { engine in
            try engine.setLayerAssistantProtected(id: layer.id, protected: protect)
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
        if !setOpacity(opacity) { opacity = Self.percent(layer.opacity) }
    }

    private static func percent(_ opacity: Float) -> Double {
        Double((opacity * 1_000_000).rounded()) / 10_000
    }

    private func setOpacity(_ percent: Double) -> Bool {
        guard !document.isLocked, !document.state.isLocked(layer.id) else { return false }
        let value = Float((percent / 100).clamped(to: 0...1))
        if value == layer.opacity { return true }
        return document.performEngineEdit("Change Opacity") { engine in
            try engine.setLayerOpacity(id: layer.id, opacity: value)
        }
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
