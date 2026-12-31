// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// One conversation as Map › Conversation History… lists it.
struct ConversationHistoryRow: Identifiable, Equatable, Sendable {
    var id: UUID
    var title: String
    var createdAt: Date
    var updatedAt: Date
    var runCount: Int
    var bytes: Int64
}

/// What the sheet shows about the map's history.
struct ConversationHistorySnapshot: Equatable, Sendable {
    var rows: [ConversationHistoryRow]
    /// Bytes of this map's history files.
    var documentBytes: Int64
    /// Bytes of every map's history on this Mac.
    var totalBytes: Int64
    /// nil keeps history forever.
    var retentionDays: Int?
    /// The map was copied from another (Save As, Duplicate) that has history.
    var parentHasHistory: Bool
}

/// The retention choices the sheet offers.
enum HistoryRetentionChoice: Int, CaseIterable, Identifiable, Sendable {
    case forever = 0
    case days30 = 30
    case days90 = 90

    var id: Int { rawValue }
    var days: Int? { self == .forever ? nil : rawValue }

    init(days: Int?) {
        self = days.flatMap { HistoryRetentionChoice(rawValue: $0) } ?? .forever
    }

    var title: String {
        switch self {
        case .forever: "Keep forever"
        case .days30: "30 days"
        case .days90: "90 days"
        }
    }
}

/// The conversation store behind the sheet (`ConversationHistorySheet` adapts
/// CartoAgent's `ConversationService`; tests use a fake).
@MainActor
protocol ConversationHistoryBackend: AnyObject {
    func load() throws -> ConversationHistorySnapshot
    func remove(_ id: UUID) throws
    func removeAll() throws
    func export(_ id: UUID?, to url: URL) throws
    func exportDiagnostics(to url: URL) throws
    func setRetention(days: Int?) throws
    func importFromParent() async throws -> Int
}

/// Map › Conversation History…: the map's local conversation records with delete,
/// export, diagnostics, retention and import-from-original controls (#324). The
/// consequence strings say exactly what each control changes and what it leaves.
@MainActor @Observable
final class ConversationHistoryModel {
    private(set) var snapshot: ConversationHistorySnapshot?
    /// Set when the history cannot be read: the map itself is unaffected.
    private(set) var unavailable: String?
    /// The outcome of the last action, for the sheet's status line.
    private(set) var status: String?
    private(set) var importingHistory = false
    var selection: UUID?

    @ObservationIgnored private let backend: any ConversationHistoryBackend

    init(backend: any ConversationHistoryBackend) {
        self.backend = backend
        reload()
    }

    var rows: [ConversationHistoryRow] { snapshot?.rows ?? [] }
    var retention: HistoryRetentionChoice { HistoryRetentionChoice(days: snapshot?.retentionDays) }
    /// "Import history from original…" shows only when the original has history.
    var canImportFromParent: Bool { !importingHistory && (snapshot?.parentHasHistory ?? false) }
    /// Also offered when the history cannot be read (damaged, or from a newer app):
    /// deleting removes the files without opening them, the only reset that state has.
    var canDeleteAll: Bool { unavailable != nil || !rows.isEmpty }
    /// What Delete All… says it will do, for the state the history is in.
    var deleteAllConsequence: String { unavailable == nil ? Self.deleteAllConsequence : Self.deleteUnreadableConsequence }
    var selectedRow: ConversationHistoryRow? { rows.first { $0.id == selection } }

    func reload() {
        do {
            snapshot = try backend.load()
            unavailable = nil
            if let selection, !rows.contains(where: { $0.id == selection }) { self.selection = nil }
        } catch {
            snapshot = nil
            unavailable = Self.unavailableText(error)
        }
    }

    func delete(_ row: ConversationHistoryRow) {
        perform { try self.backend.remove(row.id); return "Deleted “\(row.title)”." }
    }

    func deleteAll() {
        perform { try self.backend.removeAll(); return "Deleted this map’s conversation history." }
    }

    func reviewExport(_ scope: ConversationExportReview.Scope) -> ConversationExportReview? {
        ConversationExportReview(scope: scope, rows: rows, unreadable: unavailable != nil)
    }

    func saveReviewed(_ review: ConversationExportReview, to url: URL) {
        reload()
        guard reviewExport(review.scope) == review else {
            status = "Conversation history changed. Review the export again."
            return
        }
        switch review.scope {
        case .selected(let id): export(id, to: url)
        case .map: export(nil, to: url)
        case .diagnostics: exportDiagnostics(to: url)
        }
    }

    func export(_ id: UUID?, to url: URL) {
        perform { try self.backend.export(id, to: url); return "Exported to \(url.lastPathComponent)." }
    }

    func exportDiagnostics(to url: URL) {
        perform { try self.backend.exportDiagnostics(to: url); return "Diagnostics saved to \(url.lastPathComponent)." }
    }

    enum RetentionAction { case skip, confirm, apply }

    /// Retention is shared between windows. Never infer a safe extension
    /// from the value cached when this sheet opened.
    func reviewRetention(_ choice: HistoryRetentionChoice) -> RetentionAction {
        reload()
        guard unavailable == nil, choice != retention else { return .skip }
        return (choice.days ?? Int.max) < (retention.days ?? Int.max) ? .confirm : .apply
    }

    func setRetention(_ choice: HistoryRetentionChoice) {
        guard choice != retention else { return }
        perform { try self.backend.setRetention(days: choice.days); return Self.retentionConsequence(choice) }
    }

    @discardableResult
    func importFromParent() -> Task<Void, Never> {
        guard !importingHistory else { return Task {} }
        importingHistory = true
        return Task {
            defer { importingHistory = false }
            do {
                let count = try await backend.importFromParent()
                status = count == 0 ? "Nothing new to import." : "Imported \(count) conversation\(count == 1 ? "" : "s")."
            } catch { status = "Failed: \(error.localizedDescription)" }
            reload()
        }
    }

    private func perform(_ action: () throws -> String) {
        do { status = try action() } catch { status = "Failed: \(error.localizedDescription)" }
        reload()
    }

    // MARK: - Consequences

    static let deleteAllTitle = "Delete this map’s conversation history?"
    static let deleteAllConsequence =
        "Removes this map's conversation records from this Mac. The map, its file and its undo history are not changed. This can't be undone."

    static let deleteUnreadableConsequence =
        "Removes this map's unreadable conversation history file from this Mac; its records can't be recovered. The map, its file and its undo history are not changed. This can't be undone."

    static func deleteOneTitle(_ row: ConversationHistoryRow) -> String { "Delete “\(row.title)”?" }
    static let deleteOneConsequence =
        "Removes this conversation's records from this Mac. The map, its file and its undo history are not changed. This can't be undone."

    static let exportConsequence =
        "Saves the conversation text, tool calls and their effects as JSON. Recognized credentials are redacted and hidden reasoning is never stored."
    static let diagnosticsConsequence =
        "Saves event metadata, model identity and app and system versions. Contains no prompts, responses or map content, and no full file paths. Nothing is sent anywhere."
    static let importConsequence =
        "Copies the original map’s conversations into this copy’s history. The original keeps its own; nothing is shared afterwards."

    static func retentionConsequence(_ choice: HistoryRetentionChoice) -> String {
        switch choice {
        case .forever: "Conversations are kept until you delete them."
        case .days30, .days90:
            "Conversations not used for \(choice.rawValue) days are deleted from this Mac, for every map: now, when the app starts and once a day while it runs. Maps are not changed."
        }
    }

    static func unavailableText(_ error: Error) -> String {
        "Conversation history is unavailable (\(error.localizedDescription)). The map is not affected and can be edited and saved as usual."
    }

    static func sizeText(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
}
