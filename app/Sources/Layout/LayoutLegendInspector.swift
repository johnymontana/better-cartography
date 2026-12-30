// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct LayoutLegendEntryID: Codable, Hashable, Sendable {
    let layer_id: String
    let rule_index: Int
    let rule_name: String
}

struct LayoutLegendEntries: Decodable {
    struct Row: Decodable, Identifiable {
        let entry_id: LayoutLegendEntryID
        let source_label: String
        let label: String
        let layer_name: String
        let sample_kind: String
        let hidden: Bool
        let override_id: String?
        var id: LayoutLegendEntryID { entry_id }
    }
    struct Orphan: Decodable {
        let entry: LayoutLegendEntryID
        let label: String?
        let hidden: Bool?
        let order: UInt32?

        var originalRule: String {
            entry.rule_name.isEmpty ? "Rule \(entry.rule_index + 1)" : entry.rule_name
        }

        var retainedChanges: String {
            var values = [String]()
            if label != nil { values.append("Custom label") }
            if hidden == true { values.append("Excluded") }
            if let order { values.append("Position \(UInt64(order) + 1)") }
            return values.joined(separator: " · ")
        }
    }
    let revision: UInt64
    let entries: [Row]
    let orphans: [String: Orphan]
}

private struct LegendSettings: Decodable {
    struct Node: Decodable {
        struct Kind: Decodable {
            let frame: String
            let entries_policy: String
            let columns: Int
        }
        let kind: Kind
    }
    let node: Node
}

extension LayoutWorkspaceModel {
    var selectedLegend: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, items[0].kind == .legend else { return nil }
        return items[0]
    }

    func addLegend() {
        addFurniture(.legend, to: defaultFurnitureTarget)
    }

    @discardableResult
    func editLegend(_ id: String, revision: UInt64, expectedHistory: DocumentLifecycleControl? = nil, action: [String: Any], name: String) -> Bool {
        return document.performScopedEngineEdit(name, expectedHistory: expectedHistory, onError: { self.fail($0) }) { engine, admission in
            let data = try JSONSerialization.data(withJSONObject: action)
            return try engine.pageLegendEditOverride(admission: admission, artId: id, expectedRevision: revision, actionJson: String(decoding: data, as: UTF8.self))
        }
    }
}

extension LayoutLegendEntryID {
    var object: [String: Any] { ["layer_id": layer_id, "rule_index": rule_index, "rule_name": rule_name] }
}

@MainActor
struct LayoutLegendInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let legend: LayoutArtItem
    @State private var entries: LayoutLegendEntries?
    @State private var settings: LegendSettings.Node.Kind?
    @State private var error: String?
    @State private var owner: DocumentLifecycleControl?
    @State private var editing: Rename?
    private struct Rename: Identifiable {
        let row: LayoutLegendEntries.Row
        let owner: DocumentLifecycleControl
        let revision: UInt64
        var id: LayoutLegendEntryID { row.id }
    }
    private struct Drag: Codable {
        let legend: String
        let incarnation: String
        let revision: UInt64
        let entry: LayoutLegendEntryID
    }

    var body: some View {
        Group {
            Section("Linked legend") {
                if let settings {
                    Picker("Linked frame", selection: binding(settings.frame, key: "frame")) {
                        ForEach(model.furnitureTargets) { Text($0.title).tag($0.id) }
                    }
                    Picker("Entries", selection: binding(settings.entries_policy, key: "entries_policy")) {
                        Text("All configured rules").tag("all_rules")
                        Text("Visible at frame scale").tag("visible_in_frame")
                    }
                    Stepper("Columns · \(settings.columns)", value: binding(settings.columns, key: "columns"), in: 1...6)
                }
                if let error { Text(error).foregroundStyle(.red) }
            }
            if let entries {
                if !entries.orphans.isEmpty {
                    Section("Orphaned edits") {
                        Label("\(entries.orphans.count) unmatched · kept out of print", systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.secondary)
                        ForEach(entries.orphans.keys.sorted(), id: \.self) { key in
                            if let edit = entries.orphans[key] {
                                VStack(alignment: .leading) {
                                    let layer = model.document.state.layers.first { $0.id == edit.entry.layer_id }
                                    Text(edit.label ?? edit.originalRule)
                                    Text("\(layer?.name ?? "Missing layer") · \(edit.originalRule)")
                                        .font(.caption).foregroundStyle(.secondary)
                                    Text(edit.retainedChanges).font(.caption)
                                    Text("Reassigning transfers these edits.").font(.caption).foregroundStyle(.secondary)
                                    Menu("Reconcile…") {
                                        ForEach(entries.entries.filter { $0.override_id == nil }) { row in
                                            Button("Assign to \(row.layer_name) · \(row.source_label)") {
                                                apply(["op": "reconcile", "override_id": key, "entry_id": row.id.object], entries.revision, "Reconcile Legend Entry")
                                            }
                                        }
                                        Button("Discard orphaned edit") {
                                            apply(["op": "reconcile", "override_id": key, "entry_id": NSNull()], entries.revision, "Discard Orphaned Legend Edit")
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Section {
                    ForEach(entries.entries) { row in entryRow(row, in: entries) }
                    if entries.entries.isEmpty { Text("The linked frame has no configured samples.") }
                } header: { Text("Legend entries") } footer: {
                    Text("Drag entries to order them. Visibility at frame scale uses layer and rule settings.")
                }
            }
        }
        .disabled(!legend.isSelectable || !model.canAddFurniture)
        .onChange(of: model.document.state.refreshGeneration, initial: true) { reload() }
        .sheet(item: $editing) { draft in
            LayoutLegendRename(text: draft.row.label) { label in
                let changed = model.editLegend(legend.id, revision: draft.revision, expectedHistory: draft.owner,
                    action: ["op": "set", "entry_id": draft.id.object, "label": label], name: "Rename Legend Entry")
                if changed || (label == draft.row.label && entries?.revision == draft.revision) {
                    editing = nil
                    model.clearError()
                }
                reload()
            } cancel: { editing = nil } error: { model.errorMessage }
        }
    }

    @ViewBuilder private func entryRow(_ row: LayoutLegendEntries.Row, in list: LayoutLegendEntries) -> some View {
        HStack {
            VStack(alignment: .leading) {
                Text(row.label).strikethrough(row.hidden)
                if row.label != row.source_label {
                    Text("Source · \(row.source_label)").font(.caption).foregroundStyle(.secondary)
                }
                Text("\(row.layer_name) · \(row.sample_kind)").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button { if let owner { editing = Rename(row: row, owner: owner, revision: list.revision) } } label: { Image(systemName: "pencil") }
                .accessibilityLabel("Rename \(row.label)")
            Button {
                apply(["op": "set", "entry_id": row.id.object, "hidden": !row.hidden], list.revision, "Change Legend Visibility")
            } label: { Image(systemName: row.hidden ? "eye.slash" : "eye") }
                .accessibilityLabel(row.hidden ? "Show \(row.label)" : "Hide \(row.label)")
        }
        .buttonStyle(.borderless)
        .contentShape(Rectangle())
        .draggable(dragText(row.id, list.revision))
        .dropDestination(for: String.self) { strings, _ in
            guard let text = strings.first, let drag = try? JSONDecoder().decode(Drag.self, from: Data(text.utf8)),
                  drag.legend == legend.id, drag.incarnation == owner?.incarnationId(), drag.revision == list.revision else { return false }
            return move(drag.entry, to: row.id, in: list)
        }
        .contextMenu {
            Button("Rename…") { if let owner { editing = Rename(row: row, owner: owner, revision: list.revision) } }
            Button("Restore Source Label") { apply(["op": "set", "entry_id": row.id.object, "label": NSNull()], list.revision, "Restore Source Label") }
            if let index = list.entries.firstIndex(where: { $0.id == row.id }) {
                if index > 0 { Button("Move Up") { _ = move(row.id, to: list.entries[index - 1].id, in: list) } }
                if index + 1 < list.entries.count { Button("Move Down") { _ = move(row.id, to: list.entries[index + 1].id, in: list) } }
            }
        }
    }

    private func dragText(_ entry: LayoutLegendEntryID, _ revision: UInt64) -> String {
        guard let owner, let value = try? JSONEncoder().encode(Drag(legend: legend.id, incarnation: owner.incarnationId(), revision: revision, entry: entry)) else { return "" }
        return String(decoding: value, as: UTF8.self)
    }

    private func move(_ id: LayoutLegendEntryID, to target: LayoutLegendEntryID, in list: LayoutLegendEntries) -> Bool {
        var ids = list.entries.map(\.id)
        guard let source = ids.firstIndex(of: id), let dest = ids.firstIndex(of: target), source != dest else { return false }
        ids.remove(at: source)
        ids.insert(id, at: dest)
        return apply(["op": "reorder", "entry_ids": ids.map(\.object)], list.revision, "Reorder Legend Entries")
    }

    @discardableResult private func apply(_ action: [String: Any], _ revision: UInt64, _ name: String) -> Bool {
        guard let owner else { return false }
        let changed = model.editLegend(legend.id, revision: revision, expectedHistory: owner, action: action, name: name)
        if changed { model.clearError() }
        reload()
        return changed
    }

    private func binding<T>(_ current: T, key: String) -> Binding<T> {
        let revision = entries?.revision
        let observedOwner = owner
        return Binding(get: { current }, set: { value in
            guard let revision, let observedOwner else { return }
            let changed = model.document.performScopedEngineEdit("Edit Legend", expectedHistory: observedOwner, onError: { model.fail($0) }) { engine, admission in
                let data = try JSONSerialization.data(withJSONObject: [key: value])
                return try engine.pageLegendSetNative(admission: admission, artId: legend.id, expectedRevision: revision, patchJson: String(decoding: data, as: UTF8.self))
            }
            if changed { model.clearError() }
            reload()
        })
    }

    private func reload() {
        do {
            let engine = model.document.engine
            let decoder = JSONDecoder()
            let lifecycle = engine.documentLifecycleControl()
            let revision = engine.revision()
            settings = try decoder.decode(LegendSettings.self, from: Data(engine.pageLegendGet(artId: legend.id).utf8)).node.kind
            entries = try decoder.decode(LayoutLegendEntries.self, from: Data(engine.pageLegendOverrides(artId: legend.id).utf8))
            guard entries?.revision == revision, lifecycle.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                throw EngineError.Failed(message: "The legend changed while its entries were loading.")
            }
            owner = lifecycle
            error = nil
        } catch { owner = nil; self.error = error.localizedDescription; entries = nil; settings = nil }
    }
}

private struct LayoutLegendRename: View {
    @State var text: String
    let save: (String) -> Void
    let cancel: () -> Void
    let error: () -> String?
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Rename legend entry").font(.headline)
            TextField("Label", text: $text)
            if let error = error() { Text(error).foregroundStyle(.red) }
            HStack {
                Spacer()
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Button("Rename") { save(text) }.keyboardShortcut(.defaultAction)
                    .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }.padding().frame(width: 340)
    }
}
