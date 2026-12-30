// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Keep each engine row atomic. Several leaf differences may belong to
/// one compensation, so they share a single clearly scoped action.
struct AppliedProposalGroup: Identifiable {
    let id: String
    let name: String
    var rows: [AgentProposalStatus.Row]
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
        switch revertState {
        case "available": "Adds one Undo step"
        case "conflict": "Keep current. The value or its source has changed."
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
                        Text(group.rows.count == 1 ? "1 edit" : "\(group.rows.count) edits").font(.caption)
                    }.help(group.id).accessibilityElement(children: .combine)
                    ForEach(group.rows) { row in
                        let changes = row.changes
                        let action = model.revertReview(rowID: row.rowID)
                        let label = changes.count == 1 ? changes.first?.label ?? "Edit" : "Entire Edit"
                        CartoProposalChangeTable(changes: changes)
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
        Text(model.rowIsLocked(row) ? "Unlock the document or layer to revert." : row.explanation)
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
