// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import SwiftUI

/// Preserve the full stroke appearance, CRS, and interval for each grid when
/// editing a label. The engine returns calculated fields alongside its spec.
struct LayoutGridRow: Decodable {
    let index: Int
    let kind: JSONValue
    let interval: JSONValue
    let style: JSONValue
    let labels: LayoutGridLabels?
    let placedLabels: Int
    let suppressedLabels: Int
    let warnings: [String]?

    var isProjected: Bool { kind["type"]?.stringValue == "projected" }
    var name: String { "\(index + 1). " + (isProjected ? "Projected grid" : "Graticule") }

    func spec(labels: LayoutGridLabels?) throws -> JSONValue {
        var grid = ["kind": kind, "interval": interval, "style": style]
        if let labels {
            grid["labels"] = try JSONValue.parse(CatalogJSON.encodeText(labels))
        }
        return .object(grid)
    }
}

struct LayoutGridLabels: Codable, Equatable {
    struct Face: Codable, Equatable {
        var family = "Helvetica"
        var sizePt = 8.0
        var weight = 400
        var italic = false
    }
    var sides = ["top", "right", "bottom", "left"]
    var format: String
    var precision = 0
    var inside = false
    var offsetPt = 3.0
    var font = Face()
    var color = "#303030"
}

/// A sheet captures document identity and the complete grid specifications.
/// The operation either edits that array or reports that it has changed.
struct LayoutGridDraft: Identifiable {
    let id = UUID()
    let frameID: String
    let incarnation: String?
    let initial: [JSONValue]
    let index: Int?
    let projected: Bool
    var enabled: Bool
    var labels: LayoutGridLabels
    var gridCRS = ""
}

extension LayoutWorkspaceModel {
    func gridRows(for frameID: String) throws -> [LayoutGridRow] {
        struct List: Decodable { let grids: [LayoutGridRow] }
        return try CatalogJSON.decode(List.self, from: document.engine.artFrameGrids(artId: frameID)).grids
    }

    func gridDraft(frameID: String, rows: [LayoutGridRow], row: LayoutGridRow?,
                   projected: Bool) throws -> LayoutGridDraft {
        let isProjected = row?.isProjected ?? projected
        return try LayoutGridDraft(frameID: frameID, incarnation: session(),
                                   initial: rows.map { try $0.spec(labels: $0.labels) },
                                   index: row?.index, projected: isProjected,
                                   enabled: row == nil || row?.labels != nil,
                                   labels: row?.labels ?? LayoutGridLabels(format: isProjected ? "metres" : "decimal_degrees"))
    }

    @discardableResult
    func applyGridDraft(_ draft: LayoutGridDraft) -> Bool {
        do {
            guard let incarnation = draft.incarnation, session() == incarnation,
                  selectedFrameItem?.id == draft.frameID else {
                refuse("Select this map frame again to edit its grid labels.")
                return false
            }
            var grids = draft.initial
            let labels = draft.enabled ? draft.labels : nil
            if let index = draft.index {
                guard grids.indices.contains(index), case .object(var grid) = grids[index] else { return false }
                grid["labels"] = try labels.map { try JSONValue.parse(CatalogJSON.encodeText($0)) }
                grids[index] = .object(grid)
            } else {
                var kind: [String: JSONValue] = ["type": .string(draft.projected ? "projected" : "graticule")]
                let crs = draft.gridCRS.trimmingCharacters(in: .whitespacesAndNewlines)
                if draft.projected && !crs.isEmpty {
                    kind["crs"] = .object(["kind": .string("proj"), "definition": .string(crs)])
                }
                var grid: [String: JSONValue] = ["kind": .object(kind)]
                if let labels { grid["labels"] = try JSONValue.parse(CatalogJSON.encodeText(labels)) }
                grids.append(.object(grid))
            }
            var refused = false
            document.performScopedEngineEdit("Set Frame Grid Labels", onError: { error in
                refused = true
                self.fail(error)
            }) { engine, admission in
                try engine.artFrameGridSetNative(admission: admission, incarnation: incarnation, artId: draft.frameID,
                                                 expectedJson: JSONValue.array(draft.initial).jsonText,
                                                 gridsJson: JSONValue.array(grids).jsonText)
            }
            if !refused { clearError() }
            return !refused
        } catch {
            fail(error)
            return false
        }
    }
}

@MainActor
struct FrameGridLabelsSection: View {
    @Bindable var model: LayoutWorkspaceModel
    let frame: LayoutFrameRecord
    @State private var rows: [LayoutGridRow] = []
    @State private var readError: String?
    @State private var draft: LayoutGridDraft?

    var body: some View {
        Section("Grid labels") {
            if let readError {
                Text(readError).foregroundStyle(.red)
            } else {
                ForEach(rows, id: \.index) { row in
                    VStack(alignment: .leading) {
                        Button(row.name) { edit(row) }
                        if row.labels != nil {
                            Text("\(row.placedLabels) placed · \(row.suppressedLabels) suppressed")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        ForEach(row.warnings ?? [], id: \.self) { Text($0).font(.caption) }
                    }
                }
                Menu("Add Grid") {
                    Button("Graticule…") { edit(nil) }
                    Button("Projected Grid…") { edit(nil, projected: true) }
                }
                .disabled(rows.count >= 8)
            }
        }
        .task(id: model.document.state.pageGeneration) {
            do { rows = try model.gridRows(for: frame.id); readError = nil }
            catch { rows = []; readError = error.localizedDescription }
        }
        .sheet(item: $draft) { initial in
            FrameGridLabelsEditor(model: model, initial: initial)
        }
    }

    private func edit(_ row: LayoutGridRow?, projected: Bool = false) {
        do {
            model.clearError()
            draft = try model.gridDraft(frameID: frame.id, rows: rows, row: row, projected: projected)
        } catch { model.fail(error) }
    }
}

@MainActor
private struct FrameGridLabelsEditor: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var draft: LayoutGridDraft
    @State private var offset: String
    @State private var typeSize: String
    @Environment(\.dismiss) private var dismiss

    init(model: LayoutWorkspaceModel, initial: LayoutGridDraft) {
        self.model = model
        _draft = State(initialValue: initial)
        _offset = State(initialValue: LayoutFrameRecord.formatCoordinate(initial.labels.offsetPt))
        _typeSize = State(initialValue: LayoutFrameRecord.formatCoordinate(initial.labels.font.sizePt))
    }

    var body: some View {
        VStack(alignment: .leading) {
            Text(draft.projected ? "Projected grid labels" : "Graticule labels").font(.title2)
            Form {
                if draft.projected && draft.index == nil {
                    TextField("Grid CRS", text: $draft.gridCRS, prompt: Text("Frame CRS, or EPSG:32612"))
                }
                Toggle("Show edge labels and ticks", isOn: $draft.enabled)
                Group {
                    LabeledContent("Edges") {
                        HStack {
                            ForEach(["top", "right", "bottom", "left"], id: \.self) { side in
                                Toggle(side.capitalized, isOn: Binding(get: { draft.labels.sides.contains(side) }, set: { on in
                                    draft.labels.sides.removeAll { $0 == side }
                                    if on { draft.labels.sides.append(side) }
                                }))
                                .toggleStyle(.button)
                            }
                        }
                    }
                    Picker("Format", selection: $draft.labels.format) {
                        if draft.projected { Text("Metres").tag("metres") }
                        else {
                            Text("Decimal degrees").tag("decimal_degrees")
                            Text("Degrees, minutes, seconds").tag("dms")
                        }
                    }
                    Stepper("Decimal places  \(draft.labels.precision)", value: $draft.labels.precision, in: 0...6)
                    Toggle("Inside the frame", isOn: $draft.labels.inside)
                    TextField("Offset (pt)", text: $offset)
                    TextField("Font family", text: $draft.labels.font.family)
                    TextField("Type size (pt)", text: $typeSize)
                    Stepper("Font weight  \(draft.labels.font.weight)", value: $draft.labels.font.weight, in: 1...1000, step: 50)
                    Toggle("Italic", isOn: $draft.labels.font.italic)
                    TextField("Text colour", text: $draft.labels.color, prompt: Text("#303030"))
                }
                .disabled(!draft.enabled)
            }
            .formStyle(.grouped)
            if let error = model.errorMessage { Text(error).foregroundStyle(.red) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Apply") { apply() }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding().frame(width: 450, height: 580)
    }

    private func apply() {
        if draft.enabled {
            guard let offsetValue = LayoutFrameRecord.parseCoordinate(offset),
                  let sizeValue = LayoutFrameRecord.parseCoordinate(typeSize) else {
                model.refuse("Enter a numeric offset and type size in points.")
                return
            }
            draft.labels.offsetPt = offsetValue
            draft.labels.font.sizePt = sizeValue
        }
        if model.applyGridDraft(draft) { dismiss() }
    }
}
