// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

@MainActor
struct LayoutTextStylesLibrary: View {
    let model: LayoutWorkspaceModel
    @Environment(\.dismiss) private var dismiss
    @State private var owner: DocumentLifecycleControl?
    @State private var library: TypographyLibrary?
    @State private var target: TypographyTarget?
    @State private var choice: String?
    @State private var name = ""
    @State private var kind = "character"
    @State private var removing = false
    @State private var replacement = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Graphic & Text Styles").font(.title2.bold())
            if let library {
                Text("Text styles in this document").font(.headline)
                Picker("Style", selection: $choice) {
                    Text("Choose a style").tag(String?.none)
                    ForEach(library.styles) { entry in
                        Text("\(entry.style.name) · \(entry.style.kind)").tag(Optional(entry.id))
                    }
                }.disabled(removing)
                if let entry = library.styles.first(where: { $0.id == choice }) {
                    let children = library.children(of: entry)
                    Text("\(entry.text_count) text block\(entry.text_count == 1 ? "" : "s") · \(entry.run_count) run\(entry.run_count == 1 ? "" : "s") · \(children.count) derived style\(children.count == 1 ? "" : "s")")
                        .font(.callout).foregroundStyle(.secondary)
                    if removing {
                        Text("Choose a replacement for all users and derived styles, or cancel.")
                        Picker("Replacement", selection: $replacement) {
                            Text("Choose replacement").tag("")
                            ForEach(library.replacements(for: entry)) { Text($0.style.name).tag($0.id) }
                        }
                        HStack {
                            Button("Cancel") { removing = false; replacement = "" }
                            Button("Replace and Delete", role: .destructive) {
                                delete(entry, replacement: replacement)
                            }.disabled(replacement.isEmpty)
                        }
                    } else {
                        HStack {
                            Button("Apply to Selection") { apply(entry) }.disabled(target == nil)
                            Button("Redefine from Selection") { redefine(entry) }
                                .disabled(selectedProps(kind: entry.style.kind) == nil)
                            Button("Delete…", role: .destructive) {
                                if entry.text_count + entry.run_count + children.count == 0 { delete(entry, replacement: nil) }
                                else { replacement = ""; removing = true }
                            }
                        }
                    }
                }
                Divider()
                Text("Create from selection").font(.headline)
                if let target { Text(target.scope).font(.callout) }
                if target?.record.text.selection.mixed.isEmpty == false {
                    Text("The range has mixed values. Select uniformly formatted characters to create or redefine a style.")
                        .font(.callout).foregroundStyle(.secondary)
                } else if target == nil {
                    Text("Select page text to create, apply or redefine a style.").font(.callout).foregroundStyle(.secondary)
                }
                HStack {
                    TextField("Style name", text: $name)
                    Picker("Kind", selection: $kind) {
                        Text("Character").tag("character"); Text("Paragraph").tag("paragraph")
                    }.labelsHidden()
                }
                Button("Create Style") { create() }
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || selectedProps(kind: kind) == nil || removing)
            } else { Text("The text style library is unavailable for this document.") }
            if let error = model.errorMessage { Text(error).foregroundStyle(.red) }
            HStack { Button("Refresh") { refresh() }; Spacer(); Button("Done") { dismiss() } }
        }
        .padding(20).frame(minWidth: 440)
        .onAppear { owner = model.document.engine.documentLifecycleControl(); refresh() }
    }

    private func refresh() {
        guard let owner, !owner.isClosed(), model.session() == owner.incarnationId() else {
            model.refuse("Close this library and reopen it in the current document."); return
        }
        library = model.typeLibrary()
        target = model.typographyTarget()
        if let record = library, target?.record.revision != record.revision { target = nil }
        if library?.styles.contains(where: { $0.id == choice }) != true { choice = library?.styles.first?.id }
        removing = false
    }

    private func selectedProps(kind: String) -> [String: JSONValue]? {
        guard let target, target.record.text.selection.mixed.isEmpty else { return nil }
        var props = target.record.text.selection.common
        if props["fill"] == nil { props["fill"] = .null }
        if kind == "paragraph" {
            for key in ["align","leading_pt","space_before_pt","space_after_pt","indent_pt"] {
                props[key] = target.record.text.node.kind[key] ?? (key == "leading_pt" ? .null : .integer(0))
            }
        }
        return props
    }

    private func create() {
        guard var spec = selectedProps(kind: kind) else { return }
        spec["name"] = .string(name.trimmingCharacters(in: .whitespacesAndNewlines))
        spec["kind"] = .string(kind)
        let desired = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if edit(["action": .string("add_style"), "spec": .object(spec)], "Create Text Style", selection: target) {
            choice = library?.styles.first { $0.style.name == desired }?.id
            name = ""
        }
    }

    private func redefine(_ entry: TypographyLibrary.Entry) {
        guard let props = selectedProps(kind: entry.style.kind) else { return }
        _ = edit(["action": .string("redefine"), "style_id": .string(entry.id), "update": .object(props)],
                 "Redefine " + entry.style.name, selection: target)
    }

    private func apply(_ entry: TypographyLibrary.Entry) {
        guard let target else { return }
        var request: [String: JSONValue] = ["action": .string("apply"), "art_id": .string(target.record.text.node.id), "style_id": .string(entry.id)]
        if entry.style.kind == "character" { request["range"] = target.bytes }
        _ = edit(request, "Apply " + entry.style.name, selection: target)
    }

    private func delete(_ entry: TypographyLibrary.Entry, replacement: String?) {
        var request: [String: JSONValue] = ["action": .string("remove"), "style_id": .string(entry.id)]
        if let replacement { request["replacement"] = .string(replacement) }
        _ = edit(request, "Remove " + entry.style.name, selection: nil)
    }

    private func edit(_ request: [String: JSONValue], _ label: String, selection: TypographyTarget?) -> Bool {
        guard let owner, let library else { return false }
        let accepted = model.applyType(request, label: label, revision: library.revision, owner: owner, selection: selection)
        if accepted { refresh() }
        return accepted
    }
}
