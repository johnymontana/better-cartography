// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Keep each engine row atomic. Several leaf differences may belong to
/// one compensation, so they share a single clearly scoped action.
struct AppliedProposalGroup: Identifiable {
    let id: String
    let name: String
    var rows: [AgentProposalStatus.Row]
    var editCount: Int { rows.filter { $0.revertState != "not_applied" }.count }
}

extension AgentProposalStatus {
    func groups(originalNames: [String: String]) -> [AppliedProposalGroup] {
        var result: [AppliedProposalGroup] = []
        var positions: [String: Int] = [:]
        for row in rows {
            let parts = row.path.split(separator: "/")
            let target: String
            if let layer = row.layerID { target = layer }
            else if parts.count >= 4, parts.first == "pages" { target = "\(parts[1]):\(parts[2])" }
            else { target = row.path }
            if let index = positions[target] { result[index].rows.append(row) }
            else {
                let name = originalNames[target] ?? (row.path == "/view/extent" ? "Map view" : target)
                positions[target] = result.count
                result.append(.init(id: target, name: name, rows: [row]))
            }
        }
        return result
    }
}

extension AgentProposalStatus.Row {
    var changes: [CartoProposalChange] {
        let step = AgentProposalRecord.Step(operation: operation, path: path, before: before, after: after, layerID: layerID)
        return AgentProposalRecord.differences(in: [step]).map { change in
            .init(id: change.id, label: change.label, before: change.before, after: change.after)
        }
    }

    var explanation: String {
        if conflicts.contains(where: { $0["kind"]?.stringValue == "target_removed" }) {
            return "The original target was removed."
        }
        if conflicts.contains(where: { $0["kind"]?.stringValue == "document_replaced" }) {
            return "The original document was replaced."
        }
        return switch revertState {
        case "available": "Adds one Undo step"
        case "conflict": "Keep current. This change or its dependencies no longer match."
        case "reverted": "Reverted · the earlier value was restored"
        case "not_applied": "No change to revert"
        default: "This change can’t be reverted separately."
        }
    }
}

struct AppliedProposalHistory: View {
    let model: AgentProposalModel
    let status: AgentProposalStatus

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Assistant · Applied changes", systemImage: "clock.arrow.circlepath")
                .font(.callout.weight(.medium))
            ForEach(status.groups(originalNames: model.originalNames)) { group in
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(group.name).font(.headline)
                        if group.name != group.id {
                            Text(group.id.prefix(8)).font(.caption.monospaced()).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(group.editCount == 1 ? "1 edit" : "\(group.editCount) edits").font(.caption)
                    }.help(group.id).accessibilityElement(children: .combine)
                    ForEach(group.rows) { row in
                        let changes = row.changes
                        let action = model.revertReview(rowID: row.rowID)
                        let label = changes.count == 1 ? changes.first?.label ?? "Edit" :
                            (row.path.hasPrefix("/labels/") ? "Label \(row.path.dropFirst(8))" : "Entire Edit")
                        CartoProposalChangeTable(changes: changes, tableLabel: "Applied values")
                        ViewThatFits(in: .horizontal) {
                            HStack {
                                explanation(row)
                                Spacer()
                                revertButton(action, label: label, target: group.name)
                            }
                            VStack(alignment: .leading, spacing: 4) {
                                explanation(row)
                                revertButton(action, label: label, target: group.name)
                            }
                        }
                        Divider()
                    }
                }
            }
        }
    }

    private func explanation(_ row: AgentProposalStatus.Row) -> some View {
        Text(row.revertState == "available" && model.rowIsLocked(row) ? "Unlock the document or layer to revert." : row.explanation)
            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }

    private func revertButton(_ review: AgentProposalModel.RevertReview?, label: String, target: String) -> some View {
        Button("Revert \(label)") {
            guard let review else { return }
            Task { await model.revert(review: review) }
        }
        .controlSize(.small)
        .disabled(review == nil)
        .accessibilityLabel("Revert \(label) on \(target)")
        .help("Restore this edit on \(target) as a new Undo step.")
    }
}

struct EarlierProposalSheet: View {
    let entry: MapHistoryEntry
    let document: MapDocument
    @State private var model: AgentProposalModel
    @Environment(\.dismiss) private var dismiss

    init(entry: MapHistoryEntry, document: MapDocument) {
        self.entry = entry
        self.document = document
        _model = State(initialValue: AgentProposalModel(document: document))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            StudioHeading(entry.label, isTarget: true)
            if model.isBusy { ProgressView().controlSize(.small) }
            if let status = model.status {
                ScrollView { AppliedProposalHistory(model: model, status: status) }
            }
            if let message = model.message { Text(message).fixedSize(horizontal: false, vertical: true) }
            HStack {
                if model.hasAppliedCard { Button("Refresh status") { model.refreshStatus() }.disabled(model.isBusy) }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction).disabled(model.isBusy)
            }
        }
        .frame(width: 380, height: 340)
        .padding(18)
        .interactiveDismissDisabled(model.isBusy)
        .task { await model.openEarlier(entry) }
        .onChange(of: document.state.revision) { model.refreshBinding() }
        .onDisappear { model.invalidate() }
    }
}
