// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct TerrainParameterControls: View {
    @Bindable var model: TerrainEditorController
    let parameter: TerrainParameterSpec
    private var title: String {
        if parameter.key == "azimuth_deg" { return "Azimuth" }
        if parameter.key == "altitude_deg" { return "Altitude" }
        let title = parameter.title.capitalized
        if parameter.key.hasPrefix("preview.") { return "Preview · \(title)" }
        if parameter.key.hasPrefix("final_sampling.") { return "Final · \(title)" }
        let parts = parameter.key.split(separator: ".")
        if parts.first == "inputs", parts.count > 1, let index = Int(parts[1]) { return "Input \(index + 1) · \(title)" }
        return title
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch parameter.value {
            case let .number(value):
                number(value, title: title) { .number(value: $0) }
                if parameter.key == "azimuth_deg" {
                    let field = model.draft.fieldCallbacks()
                    HStack(spacing: 12) {
                        TerrainAzimuthControl(value: value, changed: { next in
                            field.perform { model.number(parameter, text: String(next)) { .number(value: $0) } }
                        }, editingChanged: { active in field.perform { model.gesture(active) } },
                           cancel: { field.perform { _ = model.interruptGesture() } })
                            .id(field.nativeRevision)
                        Text("Clockwise from processing-grid north. Map rotation is not applied to this light.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            case let .boolean(value):
                Toggle(title, isOn: Binding(get: { value }, set: {
                    model.parameter(parameter, value: .boolean(value: $0), finish: true)
                }))
            case let .choice(value):
                Picker(title, selection: Binding(get: { value }, set: {
                    model.parameter(parameter, value: .choice(value: $0), finish: true)
                })) { ForEach(parameter.choices, id: \.self) { Text($0.replacingOccurrences(of: "_", with: " ").capitalized).tag($0) } }
            case let .text(value):
                if parameter.key == "layer" {
                    Picker("Vector mask layer", selection: Binding(get: { value }, set: {
                        model.parameter(parameter, value: .text(value: $0), finish: true)
                    })) {
                        if !model.vectorLayers.contains(where: { $0.id == value }) { Text("Missing referenced layer").tag(value) }
                        ForEach(model.vectorLayers, id: \.id) { Text($0.name).tag($0.id) }
                    }
                    Text("Choose a polygon layer. Geometry and the optional mask SQL filter are checked by the terrain worker; display visibility does not affect the mask.")
                        .font(.caption).foregroundStyle(.secondary)
                } else {
                    let field = model.draft.fieldCallbacks()
                    TextField(title, text: Binding(get: { model.parameterText(parameter, value: value) }, set: { text in
                        field.perform { model.parameterText(parameter, text: text) }
                    }))
                    .onSubmit { field.perform { _ = model.flush() } }
                    .onExitCommand { field.perform { model.cancelDraft() } }
                    .id(field.nativeRevision)
                    .id(model.fieldID(parameter.key))
                    if parameter.key == "filter" { Text("Optional SQL condition owned by this mask.").font(.caption).foregroundStyle(.secondary) }
                }
            case let .numbers(values):
                ForEach(values.indices, id: \.self) { index in
                    number(values[index], title: "\(title) \(index + 1)", suffix: ".\(index)") {
                        var next = values; next[index] = $0; return .numbers(values: next)
                    }
                }
            case let .pairs(values):
                if values.count <= 128 {
                    TerrainCurveControl(points: values, changed: { model.parameter(parameter, value: .pairs(values: $0)) },
                                        editingChanged: model.gesture)
                } else { Text("Detailed curve: edit coordinates in the point table.").font(.caption) }
                LazyVStack(alignment: .leading, spacing: 8) { ForEach(values.indices, id: \.self) { index in
                    VStack(alignment: .leading) {
                        Text("Point \(index + 1)").font(.caption.bold())
                        number(values[index].first, title: "Input", unit: "0–1", suffix: ".\(index).x") {
                            var next = values; next[index].first = $0; return .pairs(values: next)
                        }
                        number(values[index].second, title: "Output", unit: "0–1", suffix: ".\(index).y") {
                            var next = values; next[index].second = $0; return .pairs(values: next)
                        }
                        Button("Remove point \(index + 1)") {
                            var next = values; next.remove(at: index)
                            model.parameter(parameter, value: .pairs(values: next), finish: true, replacingFields: true)
                        }.disabled(values.count <= 2)
                    }
                } }
                Button("Add midpoint") {
                    // An editable control point, not a new curve algorithm.
                    // Insert into the widest X gap and let Rust validate it.
                    guard let index = values.indices.dropLast().max(by: {
                        values[$0 + 1].first - values[$0].first < values[$1 + 1].first - values[$1].first
                    }) else { return }
                    var next = values
                    next.insert(TerrainPairSpec(first: (values[index].first + values[index + 1].first) / 2,
                                                second: (values[index].second + values[index + 1].second) / 2), at: index + 1)
                    model.parameter(parameter, value: .pairs(values: next), finish: true, replacingFields: true)
                }.disabled(values.count >= 4096)
            case let .stops(values):
                Text("Stop elevations are relative to the explicit reference offset. Colors and alpha are sRGB inputs.")
                    .font(.caption).foregroundStyle(.secondary)
                LazyVStack(alignment: .leading, spacing: 8) { ForEach(values.indices, id: \.self) { index in
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Stop \(index + 1)").font(.caption.bold())
                        number(values[index].elevationM, title: "Relative elevation", unit: "metres", suffix: ".\(index).height") {
                            var next = values; next[index].elevationM = $0; return .stops(values: next)
                        }
                        ColorPicker("sRGB color and alpha", selection: Binding(get: {
                            Color(.sRGB, red: values[index].red, green: values[index].green,
                                  blue: values[index].blue, opacity: values[index].alpha)
                        }, set: { color in
                            guard let rgb = NSColor(color).usingColorSpace(.sRGB) else {
                                model.error = "Choose a color representable in sRGB."; return
                            }
                            var next = values
                            next[index].red = Double(rgb.redComponent); next[index].green = Double(rgb.greenComponent)
                            next[index].blue = Double(rgb.blueComponent); next[index].alpha = Double(rgb.alphaComponent)
                            model.parameter(parameter, value: .stops(values: next))
                        }), supportsOpacity: true)
                        number(values[index].alpha, title: "Alpha", unit: "0–1", suffix: ".\(index).alpha") {
                            var next = values; next[index].alpha = $0; return .stops(values: next)
                        }
                        Button("Remove stop \(index + 1)") {
                            var next = values; next.remove(at: index)
                            model.parameter(parameter, value: .stops(values: next), finish: true, replacingFields: true)
                        }.disabled(values.count <= 2)
                    }.padding(.vertical, 5)
                } }
                Button("Add midpoint stop") {
                    guard let index = values.indices.dropLast().max(by: {
                        values[$0 + 1].elevationM - values[$0].elevationM < values[$1 + 1].elevationM - values[$1].elevationM
                    }) else { return }
                    var next = values
                    let left = values[index], right = values[index + 1]
                    next.insert(TerrainTintStopSpec(elevationM: (left.elevationM + right.elevationM) / 2,
                                                   red: left.red, green: left.green, blue: left.blue, alpha: left.alpha), at: index + 1)
                    model.parameter(parameter, value: .stops(values: next), finish: true, replacingFields: true)
                }.disabled(values.count >= 4096)
            }
        }
        .padding(.vertical, 6)
    }

    private func number(_ value: Double, title: String, unit: String? = nil, suffix: String = "",
                        replacement: @escaping (Double) -> TerrainParameterValueSpec) -> some View {
        let bounds: ClosedRange<Double>?
        if suffix.isEmpty, let minimum = parameter.minimum, let maximum = parameter.maximum, minimum < maximum {
            bounds = minimum...maximum
        } else { bounds = nil }
        let field = model.draft.fieldCallbacks()
        return TerrainNumberControl(title: title, unit: unit ?? parameter.unit, field: field,
            text: Binding(get: { model.numberText(parameter.key, value: value, suffix: suffix) }, set: { text in
                field.perform { model.number(parameter, suffix: suffix, text: text, value: replacement) }
            }), value: value, slider: bounds, sliderStep: parameter.step,
            valueChanged: { value in field.perform { model.number(parameter, suffix: suffix, text: String(value), value: replacement) } },
            editingChanged: { editing in field.perform { model.gesture(editing) } },
            accept: { field.perform { _ = model.flush() } },
            cancel: { field.perform { model.cancelDraft() } },
            requestFocus: model.draft.focusRequest == model.fieldID(parameter.key, suffix: suffix),
            focusSerial: model.draft.focusSerial)
            .id(field.nativeRevision)
            .id(model.fieldID(parameter.key, suffix: suffix))
    }
}
