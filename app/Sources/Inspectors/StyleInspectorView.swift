// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Fill colour, stroke colour and stroke width of the selected vector layer,
/// shown under the layer list. The engine decides what is editable here
/// (`Engine.simpleStyle`): the first rule's values, when they are constants.
struct StyleInspectorView: View {
    let state: DocumentState
    let document: MapDocument

    var body: some View {
        if let id = state.selectedLayerID,
           let layer = state.layers.first(where: { $0.id == id }),
           layer.kind == "vector" {
            VStack(alignment: .leading, spacing: 0) {
                Divider()
                SimpleStyleEditor(layerID: id, revision: state.revision, document: document)
                    .id(id)
                    .padding(12)
                    // The engine refuses style edits to locked layers.
                    .disabled(state.isLocked(id))
            }
        }
    }
}

/// Edits one layer's simple style. A colour picker reports every drag tick,
/// so edits are debounced: the engine is called once per settled change and
/// each call is one undo step.
private struct SimpleStyleEditor: View {
    let layerID: String
    /// `DocumentState.revision`; a change means the engine may have changed
    /// the style (undo, redo, another edit), so it is read again.
    let revision: Int
    let document: MapDocument

    private static let debounceDelay = Duration.milliseconds(100)

    /// The style as the engine last reported it; `nil` when the first rule
    /// uses SQL expressions.
    @State private var engineStyle: SimpleStyle?
    @State private var loaded = false
    @State private var fill = Color.clear
    @State private var stroke = Color.clear
    @State private var width = 1.0
    @State private var pendingEdit: SimpleStyle?
    @State private var debounce: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Style").font(.headline)
            if let style = engineStyle {
                if style.fill != nil {
                    ColorPicker("Fill", selection: fillBinding)
                }
                if style.stroke != nil {
                    ColorPicker("Stroke", selection: strokeBinding)
                }
                if style.strokeWidth != nil {
                    LabeledContent("Stroke width") {
                        HStack(spacing: 4) {
                            TextField("Stroke width", value: widthBinding,
                                      format: .number.precision(.fractionLength(0...2)))
                                .labelsHidden()
                                .multilineTextAlignment(.trailing)
                                .frame(width: 56)
                            Stepper("Stroke width", value: widthBinding, in: 0...50, step: 0.1)
                                .labelsHidden()
                            Text("pt").foregroundStyle(.secondary)
                        }
                    }
                }
            } else if loaded {
                Text("This layer’s style uses SQL expressions. Edit it as JSON with `carto style`.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: revision, initial: true) { load() }
        .onDisappear { flush() }
    }

    // Bindings write the local value and schedule a commit; loading from the
    // engine writes the @State directly, so it never schedules one.

    private var fillBinding: Binding<Color> {
        Binding(get: { fill }, set: { fill = $0; scheduleCommit() })
    }

    private var strokeBinding: Binding<Color> {
        Binding(get: { stroke }, set: { stroke = $0; scheduleCommit() })
    }

    /// Non-negative, in steps of 0.01 pt so stepping by 0.1 does not write
    /// float noise (0.30000000000000004) into the style JSON.
    private var widthBinding: Binding<Double> {
        Binding(get: { width }, set: { width = max(0, ($0 * 100).rounded() / 100); scheduleCommit() })
    }

    /// Read the style from the engine. Skipped when it is what this view last
    /// committed, so a settled edit does not reset a picker the user is still
    /// dragging; an outside change (undo) drops any edit not yet committed.
    private func load() {
        let style = try? document.engine.simpleStyle(layerId: layerID)
        if loaded && style == engineStyle { return }
        loaded = true
        debounce?.cancel()
        debounce = nil
        pendingEdit = nil
        engineStyle = style
        if let c = style?.fill { fill = c.color }
        if let c = style?.stroke { stroke = c.color }
        if let w = style?.strokeWidth { width = w }
    }

    private func scheduleCommit() {
        guard let base = engineStyle else { return }
        // Only the properties the rule has; the engine leaves `nil` ones alone.
        pendingEdit = SimpleStyle(
            fill: base.fill == nil ? nil : StyleColor(fill),
            stroke: base.stroke == nil ? nil : StyleColor(stroke),
            strokeWidth: base.strokeWidth == nil ? nil : width)
        debounce?.cancel()
        debounce = Task {
            try? await Task.sleep(for: Self.debounceDelay)
            guard !Task.isCancelled else { return }
            flush()
        }
    }

    /// Send the pending edit now: one engine call, one undo step. Runs when the
    /// debounce settles and when the editor goes away (another selection).
    private func flush() {
        debounce?.cancel()
        debounce = nil
        guard let edit = pendingEdit else { return }
        pendingEdit = nil
        do {
            guard try document.engine.setSimpleStyle(layerId: layerID, style: edit) else { return }
            engineStyle = try document.engine.simpleStyle(layerId: layerID)
            document.registerEngineUndo(actionName: "Change Style")
            document.changed()
        } catch {
            document.presentError(error)
        }
    }
}

extension StyleColor {
    /// The engine colour (8-bit sRGB, straight alpha) as a SwiftUI colour.
    var color: Color {
        Color(.sRGB, red: Double(r) / 255, green: Double(g) / 255, blue: Double(b) / 255,
              opacity: Double(a) / 255)
    }

    /// A SwiftUI colour converted to sRGB and rounded to 8 bits per channel;
    /// out-of-gamut components are clamped.
    init?(_ color: Color) {
        guard let c = NSColor(color).usingColorSpace(.sRGB) else { return nil }
        func byte(_ v: CGFloat) -> UInt8 { UInt8((min(max(v, 0), 1) * 255).rounded()) }
        self.init(r: byte(c.redComponent), g: byte(c.greenComponent), b: byte(c.blueComponent),
                  a: byte(c.alphaComponent))
    }
}
