// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

enum EffectsTarget {
    case layer(String), artwork(String)

    struct Record: Decodable {
        struct Row: Identifiable, Decodable {
            struct Kind: Decodable {
                let type: String
                let size_pt, choke, opacity, dx_pt, dy_pt: Double?
                let blend: String?
                let color: JSONValue?
            }
            let id: String
            let enabled: Bool
            let kind: Kind
        }
        let name: String
        let effects: [Row]
    }

    func read(_ engine: Engine) throws -> Record {
        let json = switch self {
        case let .layer(id): try engine.layerEffectGet(layerId: id)
        case let .artwork(id): try engine.artEffectGet(artId: id)
        }
        return try JSONDecoder().decode(Record.self, from: Data(json.utf8))
    }

    func apply(_ json: String, engine: Engine, revision: UInt64, admission: NativeEditAdmission) throws -> Bool {
        switch self {
        case let .layer(id): try engine.layerEffectSetNative(admission: admission, layerId: id, expectedRevision: revision, editJson: json)
        case let .artwork(id): try engine.artEffectSetNative(admission: admission, artId: id, expectedRevision: revision, editJson: json)
        }
    }
}

extension MapWindowController {
    @IBAction func editArtworkEffects(_ sender: Any?) {
        guard isLayoutVisible, let items = layoutWorkspace?.model.selection.items, items.count == 1, let item = items.first else { return }
        showEffects(.artwork(item.id))
    }

    @IBAction func editLayerEffects(_ sender: Any?) {
        guard !isLayoutVisible, let doc = document as? MapDocument, doc.state.selectedLayerIDs.count == 1,
              let id = doc.state.selectedLayerID else { return }
        showEffects(.layer(id))
    }

    private func showEffects(_ target: EffectsTarget) {
        guard let doc = document as? MapDocument, let window, window.attachedSheet == nil else { return }
        do {
            let owner = doc.engine.documentLifecycleControl()
            let revision = doc.engine.revision()
            let record = try target.read(doc.engine)
            let content = EffectsInspector(document: doc, owner: owner, target: target, record: record,
                                          revision: revision, close: { [weak window] in
                if let window, let sheet = window.attachedSheet { window.endSheet(sheet) }
            })
            let sheet = NSWindow(contentViewController: NSHostingController(rootView: content))
            sheet.title = "Effects"
            window.beginSheet(sheet)
        } catch { doc.presentError(error) }
    }
}

@MainActor
struct EffectsInspector: View {
    let document: MapDocument
    let owner: DocumentLifecycleControl
    let target: EffectsTarget
    let record: EffectsTarget.Record
    let revision: UInt64
    let close: () -> Void
    @State private var selected = ""
    @State private var kind = "inner_glow"
    @State private var enabled = true
    @State private var size = "4"
    @State private var choke = "0"
    @State private var opacity = "1"
    @State private var dx = "2"
    @State private var dy = "2"
    @State private var color = "#ffffff"
    @State private var blend = "normal"
    @State private var failure: String?
    private let edgeKinds = ["inner_shadow", "outer_glow", "inner_glow"]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Effects · " + record.name).font(.headline)
            if case .layer = target {
                Text("Effects apply to features and imagery. Map labels draw above them.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if case .artwork = target {
                Label("Page artwork · Effects (\(record.effects.count))", systemImage: "square.stack.3d.up")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Picker("Effect stack", selection: $selected) {
                Text("Add an effect").tag("")
                ForEach(Array(record.effects.enumerated()), id: \.element.id) { i, row in
                    Text("\(i + 1). " + title(row.kind.type) + (row.enabled ? "" : " (off)")).tag(row.id)
                }
            }
            .onAppear {
                if case .artwork = target, let first = record.effects.first, selected.isEmpty {
                    selected = first.id
                    load(first.id)
                }
            }
            .onChange(of: selected) { _, id in load(id) }
            Form {
                if selected.isEmpty {
                    Picker("Effect", selection: $kind) {
                        ForEach(edgeKinds, id: \.self) { Text(title($0)).tag($0) }
                    }
                }
                Toggle("Enabled", isOn: $enabled)
                if edgeKinds.contains(kind) {
                    TextField("Size (pt)", text: $size)
                    TextField("Choke (0–1)", text: $choke)
                    TextField("Opacity (0–1)", text: $opacity)
                    if let existing = record.effects.first(where: { $0.id == selected })?.kind.color {
                        let ink = LayoutInk(existing)
                        if ink.mode != "RGB" || ink.profile != nil {
                            Text(color.isEmpty ? "Keeping \(ink.mode) · \(ink.label)" : "Replace \(ink.mode) with local RGB")
                                .font(.caption)
                        }
                    }
                    TextField("Local RGB (hex)", text: $color, prompt: Text("Keep current ink"))
                    Picker("Blend", selection: $blend) {
                        ForEach(BlendModes.all, id: \.self) { Text(BlendModes.title($0)).tag($0) }
                    }
                    if kind == "inner_shadow" {
                        TextField("Horizontal offset (pt)", text: $dx)
                        TextField("Vertical offset (pt)", text: $dy)
                    }
                }
            }
            .formStyle(.grouped)
            .frame(minHeight: 152, idealHeight: 278, maxHeight: 324)
            if let failure { Text(failure).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if !selected.isEmpty { Button("Remove") { submit(remove: true) } }
                Spacer()
                Button("Cancel", action: close).keyboardShortcut(.cancelAction)
                Button(selected.isEmpty ? "Add" : "Apply") { submit(remove: false) }.keyboardShortcut(.defaultAction)
            }
        }.padding(20).frame(minWidth: 395)
    }

    private func title(_ key: String) -> String { key.replacingOccurrences(of: "_", with: " ").capitalized }

    private func load(_ id: String) {
        failure = nil
        let row = record.effects.first { $0.id == id }
        kind = row?.kind.type ?? "inner_glow"
        enabled = row?.enabled ?? true
        size = String(row?.kind.size_pt ?? 4)
        choke = String(row?.kind.choke ?? 0)
        opacity = String(row?.kind.opacity ?? 1)
        dx = String(row?.kind.dx_pt ?? 2)
        dy = String(row?.kind.dy_pt ?? 2)
        blend = row?.kind.blend ?? "normal"
        if case let .string(hex) = row?.kind.color { color = hex }
        else { color = row == nil ? "#ffffff" : "" }
    }

    private func submit(remove: Bool) {
        if document.isLocked {
            failure = "Unlock this map before editing effects."
            return
        }
        var fields: [String: Any] = ["enabled": enabled]
        if !remove && edgeKinds.contains(kind) {
            var numbers = [("size_pt", "Size", size), ("choke", "Choke", choke), ("opacity", "Opacity", opacity)]
            if kind == "inner_shadow" {
                numbers += [("dx_pt", "Horizontal offset", dx), ("dy_pt", "Vertical offset", dy)]
            }
            for (key, title, input) in numbers {
                guard let value = Double(input.trimmingCharacters(in: .whitespacesAndNewlines)), value.isFinite else {
                    failure = "\(title) needs a finite number."
                    return
                }
                fields[key] = value
            }
            fields["blend"] = blend
            if !color.isEmpty { fields["color"] = color }
        }
        let edit: [String: Any]
        if remove { edit = ["op": "remove", "effect_id": selected] }
        else if selected.isEmpty {
            fields["kind"] = kind
            edit = ["op": "add", "spec": fields]
        } else { edit = ["op": "set", "effect_id": selected, "patch": fields] }
        var refused = false
        document.performScopedEngineEdit("Change Effects", expectedHistory: owner, onError: { error in
            refused = true
            failure = if case let EngineError.Failed(message) = error { message } else { error.localizedDescription }
        }) { engine, admission in
            let json = String(decoding: try JSONSerialization.data(withJSONObject: edit), as: UTF8.self)
            return try target.apply(json, engine: engine, revision: revision, admission: admission)
        }
        if !refused { close() }
    }
}
