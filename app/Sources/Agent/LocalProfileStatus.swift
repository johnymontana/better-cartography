// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Read-only presentation. The runner checks the captured references again
/// when the user explicitly submits. No provider is loaded by this view.
struct LocalProfileStatus: Equatable, Sendable {
    let name: String?
    let available: Bool
    let detail: String

    var title: String {
        if let name { return name + (available ? " · Available" : " · Unavailable") }
        return "On this Mac"
    }

    static let checking = Self(name: nil, available: false, detail: "Checking local models…")

    @MainActor static func read() async -> Self {
        do {
            let backend = try ModelManagerController(management: AgentResources.modelManagement(),
                store: AgentResources.modelStore, coordinator: AgentResources.coordinator)
            return try await backend.load().readiness
        } catch {
            return .init(name: nil, available: false, detail: ModelManagerModel.unavailableText(error))
        }
    }
}

extension ModelManagerSnapshot {
    @MainActor var readiness: LocalProfileStatus {
        if let problem = profileProblem { return .init(name: nil, available: false, detail: problem) }
        guard profileChosen else {
            return .init(name: nil, available: false, detail: "No model chosen. Choose a local profile or continue manually.")
        }
        guard let selected = profiles.first(where: { $0.id == selectedProfileID }) else {
            return .init(name: nil, available: false, detail: "The saved profile is missing. Choose a current profile in Models.")
        }
        if let providerProblem {
            return .init(name: selected.name, available: false, detail: providerProblem)
        }
        if !selected.blockingEntryIDs.isEmpty {
            let missing = selected.blockingEntryIDs.map { id in
                guard let row = rows.first(where: { $0.id == id }) else { return id }
                return row.name + " (" + ModelManagerModel.stateText(row.state) + ")"
            }
            return .init(name: selected.name, available: false, detail: "Check in Models · " + missing.joined(separator: ", "))
        }
        if selected.textEntryID == nil, systemModel != .available {
            return .init(name: selected.name, available: false, detail: ModelManagerModel.systemText(systemModel))
        }
        guard selected.selectable else {
            return .init(name: selected.name, available: false, detail: "Review the profile and its local files in Models.")
        }
        return .init(name: selected.name, available: true, detail: "Runs on this Mac. Resources are checked again when you send.")
    }
}

struct LocalProfileSummary: View {
    let status: LocalProfileStatus
    var compact = false
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Label(status.title, systemImage: status.available ? "checkmark.circle" : "desktopcomputer")
                .font(.callout.weight(.medium)).lineLimit(1).help(status.title)
            Text(status.detail).font(.caption).foregroundStyle(.secondary)
                .lineLimit(compact ? 2 : nil).help(status.detail)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        }
    }
}

extension Notification.Name {
    static let localProfilesUpdated = Notification.Name("com.bettercartography.localProfilesUpdated")
}
