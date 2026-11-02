// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

private struct StrokeMarkerValue: Codable {
    var shape: String
    var size_pt: Double
}

private struct EndpointSymbols: Codable {
    var start: StrokeMarkerValue?
    var end: StrokeMarkerValue?
}

private struct StrokeSlot: Decodable, Identifiable {
    struct Kind: Decodable {
        var type: String
        var width_pt: Double?
        var align: String?
        var width_profile: [[Double]]?
        var markers: EndpointSymbols?
    }
    var id: String
    var kind: Kind
}

private struct WidthStop: Identifiable {
    let id = UUID()
    var position: Double
    var width: Double
}

private struct StrokeEditorDraft: Identifiable {
    let id = UUID()
    let artID: String
    let slotID: String?
    let owner: DocumentLifecycleControl
    let revision: UInt64
    var width: Double
    var align: String
    var stops: [WidthStop]
    var symbols: EndpointSymbols

    init(artID: String, slot: StrokeSlot?, owner: DocumentLifecycleControl, revision: UInt64) {
        self.artID = artID
        slotID = slot?.id
        self.owner = owner
        self.revision = revision
        width = slot?.kind.width_pt ?? 2
        align = slot?.kind.align ?? "center"
        stops = (slot?.kind.width_profile ?? []).compactMap { pair in
            guard pair.count == 2 else { return nil }
            return WidthStop(position: pair[0], width: pair[1])
        }
        symbols = slot?.kind.markers ?? EndpointSymbols()
    }

    func payload() throws -> String {
        var fields: [String: Any] = [
            "width_pt": width, "align": align, "width_profile": stops.map { [$0.position, $0.width] },
            "markers": try JSONSerialization.jsonObject(with: JSONEncoder().encode(symbols))
        ]
        if slotID == nil {
            fields["kind"] = "stroke"
            fields["paint"] = "#273641"
        }
        return String(decoding: try JSONSerialization.data(withJSONObject: fields), as: UTF8.self)
    }
}

struct LayoutStrokeInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let item: LayoutArtItem
    @State private var strokes = [StrokeSlot]()
    @State private var owner: DocumentLifecycleControl?
    @State private var revision: UInt64 = 0
    @State private var draft: StrokeEditorDraft?
    @State private var failure: String?

    var body: some View {
        Section("Stroke details") {
            ForEach(Array(strokes.enumerated()), id: \.element.id) { index, stroke in
                Button("Edit Stroke \(index + 1)") { edit(stroke) }
            }
            Button("Add Detailed Stroke") { edit(nil) }
            if let failure { Text(failure).foregroundStyle(.red) }
        }
        .disabled(item.locked || model.document.isLocked)
        .onChange(of: model.document.state.pageGeneration, initial: true) { _, _ in load() }
        .sheet(item: $draft) { initial in
            LayoutStrokeEditor(draft: initial, locked: model.document.isLocked, apply: apply)
        }
    }

    private func load() {
        struct Record: Decodable { let slots: [StrokeSlot] }
        do {
            let engine = model.document.engine
            let stamp = engine.revision()
            let history = engine.documentLifecycleControl()
            let json = try engine.artAppearanceGet(artId: item.id)
            strokes = try JSONDecoder().decode(Record.self, from: Data(json.utf8)).slots.filter { $0.kind.type == "stroke" }
            owner = history
            revision = stamp
            failure = nil
        } catch {
            owner = nil
            strokes = []
            failure = tableErrorMessage(error)
        }
    }

    private func edit(_ slot: StrokeSlot?) {
        guard let owner else { return }
        draft = StrokeEditorDraft(artID: item.id, slot: slot, owner: owner, revision: revision)
    }

    private func apply(_ edit: StrokeEditorDraft) throws {
        try model.applyStrokeDetails(to: edit.artID, slotID: edit.slotID, json: edit.payload(),
                                     owner: edit.owner, revision: edit.revision)
        load()
    }
}

extension LayoutWorkspaceModel {
    func applyStrokeDetails(to artID: String, slotID: String?, json: String,
                            owner: DocumentLifecycleControl, revision: UInt64) throws {
        guard selection.items.count == 1, selection.items.first?.id == artID else {
            throw CocoaError(.userCancelled)
        }
        var failure: Error?
        document.performScopedEngineEdit("Edit Stroke Details", expectedHistory: owner, onError: { failure = $0 }) { engine, admission in
            try engine.artAppearanceStrokeNative(admission: admission, artId: artID,
                                                 expectedRevision: revision, slotId: slotID, draftJson: json)
        }
        if let failure { throw failure }
    }
}

private struct LayoutStrokeEditor: View {
    @State var draft: StrokeEditorDraft
    let apply: (StrokeEditorDraft) throws -> Void
    let locked: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var failure: String?
    private let shapes = ["circle", "square", "triangle", "diamond", "cross", "x", "star", "bar"]

    init(draft: StrokeEditorDraft, locked: Bool, apply: @escaping (StrokeEditorDraft) throws -> Void) {
        _draft = State(initialValue: draft)
        self.apply = apply
        self.locked = locked
    }

    var body: some View {
        VStack(alignment: .leading) {
            Text("Stroke Details").font(.title2)
            Form {
                Section("Line") {
                    TextField("Constant width (pt)", value: $draft.width, format: .number)
                    Picker("Alignment", selection: $draft.align) {
                        ForEach(["center", "inside", "outside"], id: \.self) { Text($0.capitalized).tag($0) }
                    }
                }
                Section("Width along path") {
                    if draft.stops.isEmpty { Text("Constant width").foregroundStyle(.secondary) }
                    ForEach($draft.stops) { $stop in
                        HStack {
                            TextField("Position (0–1)", value: $stop.position, format: .number)
                            TextField("Width (pt)", value: $stop.width, format: .number)
                            Button("Remove") { draft.stops.removeAll { $0.id == stop.id } }
                        }
                    }
                    HStack {
                        Button("Taper 0–6–0 pt") {
                            draft.stops = [WidthStop(position: 0, width: 0), WidthStop(position: 0.5, width: 6), WidthStop(position: 1, width: 0)]
                        }
                        Button("Add Stop") {
                            if draft.stops.isEmpty {
                                draft.stops = [WidthStop(position: 0, width: draft.width), WidthStop(position: 1, width: draft.width)]
                            } else {
                                let i = max(0, draft.stops.count - 1)
                                let previous = i > 0 ? draft.stops[i - 1].position : 0
                                draft.stops.insert(WidthStop(position: (previous + draft.stops[i].position) / 2, width: draft.width), at: i)
                            }
                        }.disabled(draft.stops.count >= 64)
                        if !draft.stops.isEmpty { Button("Use Constant Width") { draft.stops = [] } }
                    }
                }
                Section("Open path endpoints") {
                    symbol("Start", $draft.symbols.start)
                    symbol("End", $draft.symbols.end)
                }
            }.formStyle(.grouped)
            if let failure { Text(failure).foregroundStyle(.red) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Apply Stroke") {
                    do { try apply(draft); dismiss() } catch { failure = tableErrorMessage(error) }
                }.keyboardShortcut(.defaultAction).disabled(locked)
            }
        }.padding().frame(minWidth: 440, idealHeight: 580)
    }

    @ViewBuilder private func symbol(_ label: String, _ value: Binding<StrokeMarkerValue?>) -> some View {
        Picker(label + " symbol", selection: Binding(get: { value.wrappedValue?.shape ?? "" }, set: { shape in
            value.wrappedValue = shape.isEmpty ? nil : StrokeMarkerValue(shape: shape, size_pt: value.wrappedValue?.size_pt ?? 8)
        })) {
            Text("None").tag("")
            ForEach(shapes, id: \.self) { Text($0.capitalized).tag($0) }
        }
        if value.wrappedValue != nil {
            TextField(label + " size (pt)", value: Binding(get: { value.wrappedValue?.size_pt ?? 8 }, set: { size in
                value.wrappedValue?.size_pt = size
            }), format: .number)
        }
    }
}
