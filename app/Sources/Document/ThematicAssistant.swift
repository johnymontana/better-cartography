// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct ThematicPalette: Codable, Equatable {
    let name, kind, source: String
    let stops: [String]
}

struct ThematicDomain: Codable, Equatable {
    let cuts: [Double]
    let categories: [String]
    let sizeSamples: [Double]?
}

struct ThematicCatalog: Decodable {
    struct Field: Decodable {
        let name, sql, dataType: String
    }
    struct Starter: Decodable, Identifiable {
        let id, name, description, geometry: String
        let spec: ThematicRecipe
    }
    let fields: [Field]
    let starters: [Starter]
    let palettes: [ThematicPalette]
}

/// Read only the thematic companion of a StylePreset. The receiving layer
/// keeps its own symbol, label properties and manual overrides. Neither the
/// saved expressions nor the preset's style are installed from this file.
struct SavedThematicPreset: Decodable {
    let name: String
    let thematic: ThematicRecipe
    static let byteLimit = 1_048_576

    static func read(_ data: Data) throws -> Self {
        guard data.count <= byteLimit else {
            throw EngineError.Failed(message: "Select a thematic preset of at most 1 MiB.")
        }
        return try CatalogJSON.decoder.decode(Self.self, from: data)
    }
}

extension ThematicInspectorModel {
    func savedPresetData() throws -> Data {
        try checkRevision()
        let text = try document.engine.thematicPreset(layerId: layerID)
        try checkRevision()
        let data = Data(text.utf8)
        _ = try SavedThematicPreset.read(data)
        return data
    }

    /// Loading a preset produces a new draft only. Preview and Apply remain
    /// separate, and Rust binds the literal field names in the current schema.
    func bind(_ spec: ThematicRecipe, field: String, denominator: String?, policy: String) throws {
        struct Request: Encodable {
            let field: String
            let denominator: String?
            let policy: String
        }
        try checkRevision()
        let request = Request(field: field, denominator: denominator, policy: policy)
        let result = try document.engine.thematicRebind(layerId: layerID,
            specJson: CatalogJSON.encodeText(spec), requestJson: CatalogJSON.encodeText(request))
        try checkRevision()
        draft = ThematicDraft(try CatalogJSON.decode(ThematicRecipe.self, from: result))
        message = nil
    }
}

struct ThematicAssistant: View {
    @Bindable var model: ThematicInspectorModel
    @Binding var pending: SavedThematicPreset?
    @Binding var field: String
    @Binding var denominator: String
    @Binding var policy: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Menu("Start from Preset") {
                    ForEach(model.catalog?.starters ?? []) { starter in
                        Button("\(starter.name) (\(starter.geometry))") {
                            stage(.init(name: starter.name, thematic: starter.spec))
                        }.help(starter.description)
                    }
                    Divider()
                    Button("Open Preset…") { open() }
                }
                Button("Save Applied Preset…") { save() }.disabled(model.saved == nil)
                if model.catalogRequest.isLoading { ProgressView("Loading fields…").controlSize(.small) }
            }
            if let pending {
                bindingForm(pending)
            }
            if let domain = model.draft.recipe.fixedDomain {
                Text("Fixed across atlas pages • \(domain.categories.isEmpty ? domain.cuts.map { String($0) }.joined(separator: ", ") : domain.categories.joined(separator: ", "))")
                if let samples = domain.sizeSamples, model.draft.magnitude.enabled {
                    Text("Fixed legend samples • \(samples.map { String($0) }.joined(separator: ", ")) unless overridden")
                }
                Button("Edit Domain and Recalculate on Preview") { model.draft.recipe.fixedDomain = nil }
            }
        }
    }

    private func choose(_ label: String, selection: Binding<String>) -> some View {
        Picker(label, selection: selection) {
            Text("Select a field").tag("")
            ForEach(model.catalog?.fields ?? [], id: \.name) { item in
                Text("\(item.name) (\(item.dataType))").tag(item.name)
            }
        }
    }

    private func bindingForm(_ preset: SavedThematicPreset) -> some View {
        let spec = preset.thematic
        let divisor = spec.denominatorSql != nil
        return GroupBox {
            VStack(alignment: .leading) {
                Text("Bind \(preset.name) to fields").font(.headline)
                Text("\(spec.method) • \(spec.units.isEmpty ? "No units" : spec.units)\(spec.perSquareKm ? " • per square kilometre" : "")")
                choose("Value", selection: $field)
                if divisor { choose("Denominator", selection: $denominator) }
                if spec.fixedDomain != nil && spec.method != "manual" {
                    Picker("Domain", selection: $policy) {
                        Text("Keep saved classes").tag("fixed")
                        Text("Recalculate on preview").tag("recalculate")
                    }
                } else {
                    Text(spec.method == "manual" ? "Keep manual cuts." : "Calculate classes on preview.")
                }
                HStack {
                    Button("Use in Draft") {
                        do {
                            try model.bind(spec, field: field, denominator: divisor ? denominator : nil, policy: policy)
                            self.pending = nil
                        } catch { model.message = tableErrorMessage(error) }
                    }.disabled(field.isEmpty || divisor && denominator.isEmpty)
                    Button("Discard Preset") { self.pending = nil }
                }
            }.padding(4)
        }
    }

    private func stage(_ preset: SavedThematicPreset) {
        model.cancel()
        field = ""
        denominator = ""
        policy = preset.thematic.fixedDomain == nil ? "recalculate" : "fixed"
        pending = preset
        model.message = nil
    }

    private func open() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let file = try FileHandle(forReadingFrom: url)
            defer { try? file.close() }
            let data = try file.read(upToCount: SavedThematicPreset.byteLimit + 1) ?? Data()
            stage(try SavedThematicPreset.read(data))
        } catch { model.message = tableErrorMessage(error) }
    }

    private func save() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "Classification.json"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try model.savedPresetData().write(to: url, options: .atomic)
            model.message = nil
        } catch { model.message = tableErrorMessage(error) }
    }
}

struct ThematicFieldPicker: View {
    let label: String
    let fields: [ThematicCatalog.Field]
    @Binding var sql: String

    var body: some View {
        Picker(label, selection: Binding(
            get: { fields.contains { $0.sql == sql } ? sql : "" },
            set: { sql = $0 }
        )) {
            Text("None or SQL").tag("")
            ForEach(fields, id: \.name) { item in
                Text("\(item.name) (\(item.dataType))").tag(item.sql)
            }
        }.frame(maxWidth: 312).lineLimit(1).truncationMode(.middle).help(sql)
    }
}

struct ThematicRampPicker: View {
    @Bindable var model: ThematicInspectorModel
    private var palettes: [ThematicPalette] {
        var available = model.catalog?.palettes ?? []
        if let current = model.draft.recipe.palette, !available.contains(current) {
            available.insert(current, at: 0)
        }
        return available
    }

    var body: some View {
        let choices = palettes
        Picker("Palette", selection: Binding(
            get: { model.draft.recipe.palette.flatMap { choices.firstIndex(of: $0) } ?? -1 },
            set: { model.draft.recipe.palette = choices.indices.contains($0) ? choices[$0] : nil }
        )) {
            Text("Custom endpoints").tag(-1)
            ForEach(choices.indices, id: \.self) { index in
                Text("\(choices[index].name) (\(choices[index].kind))").tag(index)
            }
        }
        if let palette = model.draft.recipe.palette {
            HStack(spacing: 0) {
                ForEach(palette.stops.indices, id: \.self) { index in
                    let position = model.draft.recipe.reverse ? palette.stops.count - 1 - index : index
                    Rectangle().fill(thematicColor(palette.stops[position]))
                }
            }.frame(height: 16).accessibilityElement(children: .ignore)
                .accessibilityLabel("\(palette.name), \(palette.stops.count) colors by \(palette.source)")
            Text("\(palette.source) • \(palette.stops.count) colors").foregroundStyle(.secondary)
        } else {
            HStack {
                ThematicColorField(label: "Low", hex: $model.draft.recipe.low)
                ThematicColorField(label: "High", hex: $model.draft.recipe.high)
            }
        }
        Toggle("Reverse ramp", isOn: $model.draft.recipe.reverse)
        HStack {
            ThematicColorField(label: "Null", hex: $model.draft.recipe.nullColor)
            ThematicColorField(label: "Invalid", hex: $model.draft.recipe.invalidColor)
        }
        Text("Use a color well or type #rrggbb or #rrggbbaa.").foregroundStyle(.secondary)
    }
}

/// Engine output uses eight-bit sRGB. Typed input is validated by the
/// classification preview, so an incomplete hex entry can stay in the field.
func thematicColor(_ hex: String) -> Color {
    let digits = hex.dropFirst()
    guard hex.first == "#", digits.count == 6 || digits.count == 8,
          let value = UInt32(digits, radix: 16) else { return .clear }
    let rgba = digits.count == 6 ? value << 8 | 255 : value
    return StyleColor(r: UInt8(rgba >> 24), g: UInt8((rgba >> 16) & 255),
                      b: UInt8((rgba >> 8) & 255), a: UInt8(rgba & 255)).color
}

private struct ThematicColorField: View {
    let label: String
    @Binding var hex: String

    var body: some View {
        ColorPicker(label, selection: Binding(
            get: { thematicColor(hex) },
            set: { if let color = StyleColor($0) { hex = color.hex } }
        ))
        TextField("\(label) hex", text: $hex).labelsHidden().accessibilityLabel("\(label) hex")
    }
}

struct ThematicHistogram: View {
    let counts: [Int]

    var body: some View {
        let maximum = max(1, counts.max() ?? 0)
        VStack(alignment: .leading) {
            HStack(alignment: .bottom, spacing: 2) {
                ForEach(counts.indices, id: \.self) { index in
                    Rectangle().fill(Color.accentColor)
                        .frame(height: 48 * CGFloat(counts[index]) / CGFloat(maximum))
                        .help("Bin \(index + 1) • \(counts[index]) features")
                }
            }.frame(height: 48, alignment: .bottom).accessibilityHidden(true)
            Text("Histogram from low to high • \(counts.map { String($0) }.joined(separator: ", "))")
        }
    }
}
