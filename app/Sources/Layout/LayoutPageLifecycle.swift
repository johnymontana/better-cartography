// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// Bound to both the open incarnation and its order at drag start.
struct LayoutPageDrag: Codable, Transferable {
    let id: String
    let incarnation: String
    let revision: UInt64

    static var transferRepresentation: some TransferRepresentation {
        CodableRepresentation(contentType: UTType(exportedAs: "com.bettercartography.layout-page"))
    }
}

struct LayoutPageDependencies: Decodable, Identifiable {
    let page: String
    let incarnation: String
    let revision: UInt64
    let dependants: [Dependant]
    let replacements: [String: Assignment]
    let catalogs: [String: [Target]]

    struct Assignment: Decodable {
        let name: String
        let ownerPage: String?
        let catalog: String
    }
    let missingTargets: [MissingTarget]
    var id: String { page }

    struct Dependant: Decodable {
        let name: String
        let target: String
        let targetName: String
        let active: Int
        let held: Int
        let layer: String?
    }

    struct Target: Decodable, Identifiable {
        let id: String
        let page: String
        let name: String
    }

    struct MissingTarget: Decodable {
        let onAnotherPage: Bool
        let name: String
        let target: String
    }
}

@MainActor
extension LayoutWorkspaceModel {
    func pageDrag(_ pageID: String) -> LayoutPageDrag {
        LayoutPageDrag(id: pageID, incarnation: session() ?? "", revision: document.engine.revision())
    }

    func pageDependencies(_ pageID: String) -> LayoutPageDependencies? {
        guard finishTextEditing() else { return nil }
        do {
            let json = try document.engine.pageDependencies(pageId: pageID)
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            return try decoder.decode(LayoutPageDependencies.self, from: Data(json.utf8))
        } catch {
            fail(error)
            return nil
        }
    }

    func duplicatePage(_ pageID: String) {
        guard finishTextEditing() else { return }
        let source = pageDrag(pageID)
        var copy: LayoutPageSummary?
        let changed = document.performScopedEngineEdit("Duplicate Page", onError: fail) { engine, admission in
            let json = try engine.pageDuplicateNative(admission: admission, incarnation: source.incarnation,
                                                      revision: source.revision, pageId: pageID)
            copy = try? JSONDecoder().decode(LayoutPageSummary.self, from: Data(json.utf8))
            return true
        }
        if changed {
            clearError()
            if let copy { select(copy.id) }
        }
    }

    @discardableResult
    func movePage(_ source: LayoutPageDrag, to index: Int) -> Bool {
        guard finishTextEditing() else { return false }
        guard let destination = UInt32(exactly: index) else { return false }
        let changed = document.performScopedEngineEdit("Reorder Pages", onError: fail) { engine, admission in
            try engine.pageMoveNative(admission: admission, incarnation: source.incarnation, revision: source.revision,
                                      pageId: source.id, index: destination)
        }
        if changed { clearError(); select(source.id) }
        return changed
    }

    @discardableResult
    func removePage(_ report: LayoutPageDependencies, disposition: String?) -> Bool {
        guard finishTextEditing() else { return false }
        let before = pages
        let index = before.firstIndex { $0.id == report.page } ?? 0
        let changed = document.performScopedEngineEdit("Remove Page", onError: fail) { engine, admission in
            try engine.pageRemoveNative(admission: admission, incarnation: report.incarnation, revision: report.revision,
                                        pageId: report.page, dispositionJson: disposition)
            return true
        }
        if changed {
            clearError()
            let remaining = before.filter { $0.id != report.page }
            select(remaining.isEmpty ? nil : remaining[min(index, remaining.count - 1)].id)
        }
        return changed
    }
}

@MainActor
struct LayoutRemovePageSheet: View {
    let model: LayoutWorkspaceModel
    let report: LayoutPageDependencies
    let pageNames: [String: String]

    init(model: LayoutWorkspaceModel, report: LayoutPageDependencies) {
        self.model = model
        self.report = report
        pageNames = Dictionary(uniqueKeysWithValues: model.pages.map { ($0.id, $0.name) })
    }
    @Environment(\.dismiss) private var dismiss
    @State private var action = ""
    @State private var targets: [String: String] = [:]
    @State private var selectedAssignment = ""
    @State private var errorMessage: String?

    var body: some View {
        Form {
            Section("Remove “\(pageName(report.page))”?") {
                Text("The page and its artwork can be restored with Undo.")
                ForEach(report.missingTargets.indices, id: \.self) { index in
                    let issue = report.missingTargets[index]
                    Text(issue.onAnotherPage ? "“\(issue.name)” refers to an item on another page." :
                         "“\(issue.name)” already has a missing target.")
                }
            }
            if !report.dependants.isEmpty {
                Section("Items outside this page") {
                    ForEach(report.dependants.indices, id: \.self) { index in
                        let d = report.dependants[index]
                        Text(d.layer == nil ? "“\(d.name)” uses “\(d.targetName)”" :
                            "“\(d.name)” uses “\(d.targetName)” for \(d.active) active and \(d.held) held feature edits")
                    }
                    Picker("When removing this page", selection: $action) {
                        Text("Choose…").tag("")
                        Text("Remove dependent items and edits").tag("remove")
                        Text("Retarget to another page").tag("retarget")
                            .disabled(report.catalogs.values.contains { $0.isEmpty })
                    }
                    if action == "retarget" {
                        Picker("Item to retarget", selection: $selectedAssignment) {
                            Text("Choose…").tag("")
                            ForEach(report.replacements.keys.sorted(), id: \.self) { key in
                                if let rule = report.replacements[key] {
                                    let owner = rule.ownerPage.map(pageName) ?? "Map layers"
                                    Text("\(owner) · \(rule.name)\(targets[key] == nil ? "" : " ✓")").tag(key)
                                }
                            }
                        }
                        if let rule = report.replacements[selectedAssignment] {
                            Picker("Replacement for \(rule.name)", selection: Binding(get: { targets[selectedAssignment] ?? "" },
                                                                                       set: { targets[selectedAssignment] = $0.isEmpty ? nil : $0 })) {
                                Text("Choose…").tag("")
                                ForEach(report.catalogs[rule.catalog] ?? []) { target in
                                    Text("\(pageName(target.page)) · \(target.name)").tag(target.id)
                                }
                            }
                        }
                        Text("\(targets.count) of \(report.replacements.count) replacements assigned")
                            .foregroundStyle(.secondary)
                    }
                }
            }
            if let errorMessage { Text(errorMessage).foregroundStyle(.red) }
        }
        .formStyle(.grouped)
        .frame(minWidth: 420, idealHeight: 350)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                Button("Remove Page", role: .destructive, action: remove)
                    .disabled(!report.dependants.isEmpty && (action.isEmpty ||
                        (action == "retarget" && report.replacements.keys.contains { (targets[$0] ?? "").isEmpty })))
            }
        }
    }

    private func pageName(_ id: String) -> String { pageNames[id] ?? id }

    private func remove() {
        do {
            var disposition: String?
            if !report.dependants.isEmpty {
                let request: [String: Any] = action == "retarget" ? ["action": action, "targets": targets] : ["action": action]
                disposition = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
            }
            if model.removePage(report, disposition: disposition) { dismiss() } else { errorMessage = model.errorMessage }
        } catch { errorMessage = error.localizedDescription }
    }
}
