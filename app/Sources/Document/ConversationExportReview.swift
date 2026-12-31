// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// A contents summary, not a second export implementation. Deliberately
/// omit prompts, conversation titles, paths, model output and tool payloads.
struct ConversationExportReview: Equatable {
    enum Scope: Equatable { case selected(UUID), map, diagnostics }
    let scope: Scope
    let unreadable: Bool
    let count: Int
    let runs: Int
    let matchingIDs: Set<UUID>
    private let versions: [UUID: Date]

    init?(scope: Scope, rows: [ConversationHistoryRow], unreadable: Bool = false) {
        guard !unreadable || (scope == .diagnostics && rows.isEmpty) else { return nil }
        self.unreadable = unreadable
        self.scope = scope
        let included: [ConversationHistoryRow]
        if case .selected(let id) = scope {
            included = rows.filter { $0.id == id }
            guard included.count == 1 else { return nil }
        } else {
            guard scope == .diagnostics || !rows.isEmpty else { return nil }
            included = rows
        }
        matchingIDs = Set(included.map(\.id))
        guard matchingIDs.count == included.count else { return nil }
        versions = Dictionary(uniqueKeysWithValues: included.map { ($0.id, $0.updatedAt) })
        count = included.count
        runs = included.reduce(0) { $0 + $1.runCount }
    }

    var title: String {
        switch scope {
        case .selected: "Selected conversation"
        case .map: "All conversations for this map"
        case .diagnostics: "Diagnostics for this map"
        }
    }

    var includes: String {
        if unreadable {
            return "JSON Lines · The history store is unavailable. Includes failure category, timestamp, app and system versions."
        }
        if scope == .diagnostics {
            return "JSON Lines · Event times and kinds, run and tool IDs, outcomes, durations, sizes, model identity (including revision, runtime, quantization and weight size), app and system versions."
        }
        return "JSON · Messages, model and run records, tool calls and effects, approvals, constraints, questions and attachment metadata only. Includes this map’s identifiers and redacted session paths, even for a single conversation. Review the file before sharing it."
    }

    var excludes: String {
        scope == .diagnostics
            ? "Excludes prompts, replies, map content, tool arguments and full file paths."
            : "Excludes hidden reasoning and other maps’ conversations. Recognized credentials are redacted."
    }
}

struct ConversationExportSummary: View {
    let review: ConversationExportReview
    let cancel: () -> Void
    let proceed: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            StudioHeading(review.title, isTarget: true)
            Text(review.unreadable ? "Conversation count unavailable" : "\(review.count) \(review.count == 1 ? "conversation" : "conversations") · \(review.runs) \(review.runs == 1 ? "run" : "runs")")
                .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
            Label(review.includes, systemImage: "doc.text").fixedSize(horizontal: false, vertical: true)
            Label(review.excludes, systemImage: "lock").fixedSize(horizontal: false, vertical: true)
            Text("A file is written only after you choose a location and click Save. The app uploads nothing.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            HStack {
                Button("Cancel", action: cancel).keyboardShortcut(.cancelAction)
                Spacer()
                Button("Choose Location…", action: proceed).keyboardShortcut(.defaultAction)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
