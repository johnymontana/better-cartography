// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

extension ConversationService {
    /// The app's history directory (Application Support/Better Cartography/Conversations).
    static let app = AgentResources.conversationService
}

/// Map › Conversation History…: lists the map's local conversations (title, dates,
/// runs, size) with Export…, Delete, Delete All, Export Diagnostics…, a retention
/// choice and, on a copy whose original has history, "Import history from
/// original…" (#324). The full conversation UI is #45/#507.
struct ConversationHistorySheet: View {
    @Bindable var model: ConversationHistoryModel
    let controller: ConversationHistoryController

    @State private var review: ConversationExportReview?

    var body: some View {
        Group {
            if let review {
                ConversationExportSummary(review: review, cancel: { self.review = nil }) {
                    self.review = nil
                    controller.chooseLocation(for: review)
                }
            } else {
                management
            }
        }
        .padding(20)
        .frame(width: 690, height: 434)
    }

    private var management: some View {
        VStack(alignment: .leading, spacing: 12) {
            StudioHeading("Conversation History", isTarget: true)
            Text("Kept on this Mac only, separately from the map file. Hidden reasoning is never stored.")
                .font(.callout).foregroundStyle(.secondary)
            if let unavailable = model.unavailable {
                Label(unavailable, systemImage: "exclamationmark.triangle")
                    .frame(maxWidth: .infinity, minHeight: 200, alignment: .topLeading)
            } else if model.rows.isEmpty {
                Text("This map has no conversation history.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 200)
            } else {
                Table(model.rows, selection: $model.selection) {
                    TableColumn("Conversation", value: \.title)
                    TableColumn("Started") { Text($0.createdAt, format: .dateTime.year().month().day().hour().minute()) }
                    TableColumn("Last used") { Text($0.updatedAt, format: .relative(presentation: .named)) }
                    TableColumn("Runs") { Text("\($0.runCount)") }.width(40)
                    TableColumn("Size") { Text(ConversationHistoryModel.sizeText($0.bytes)) }.width(70)
                }
                .frame(minHeight: 200)
                .accessibilityLabel("Conversations of this map")
            }
            if let snapshot = model.snapshot {
                Text("This map: \(ConversationHistoryModel.sizeText(snapshot.documentBytes)) · All maps: \(ConversationHistoryModel.sizeText(snapshot.totalBytes))")
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                Picker("Keep conversations", selection: Binding(get: { model.retention },
                                                                 set: { controller.confirmRetention($0) })) {
                    ForEach(HistoryRetentionChoice.allCases) { Text($0.title).tag($0) }
                }
                .fixedSize()
                .disabled(model.unavailable != nil)
                .help(ConversationHistoryModel.retentionConsequence(model.retention))
                Spacer()
                if model.canImportFromParent {
                    Button("Import history from original…") { controller.confirmImport() }
                        .help(ConversationHistoryModel.importConsequence)
                }
            }
            if let status = model.status {
                Text(status).font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                Button(model.selectedRow == nil ? "Export All…" : "Export Selected…") {
                    let scope = model.selectedRow.map { ConversationExportReview.Scope.selected($0.id) } ?? .map
                    review = model.reviewExport(scope)
                }
                    .disabled(model.rows.isEmpty || model.importingHistory)
                    .help(ConversationHistoryModel.exportConsequence)
                Button("Delete…") { if let row = model.selectedRow { controller.confirmDelete(row) } }
                    .disabled(model.selectedRow == nil || model.importingHistory)
                Button("Delete All…") { controller.confirmDeleteAll() }
                    .disabled(!model.canDeleteAll || model.importingHistory)
                Button("Export Diagnostics…") {
                    review = model.reviewExport(.diagnostics)
                }.disabled(model.importingHistory)
                    .help(ConversationHistoryModel.diagnosticsConsequence)
                Spacer()
                Button("Done") { controller.close() }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .controlSize(.regular)
    }
}

/// The sheet's AppKit side: the CartoAgent backend, save panels and confirmations.
/// Reads the document id at each use (it changes when a Save As is adopted).
@MainActor
final class ConversationHistoryController: ConversationHistoryBackend {
    private let session: DocumentConversationSession
    private let engine: Engine
    private let packagePath: () -> String?
    weak var host: NSViewController?
    weak var model: ConversationHistoryModel?
    weak var document: MapDocument?
    private let incarnation: String

    init(session: DocumentConversationSession, engine: Engine, packagePath: @escaping () -> String?) {
        self.incarnation = engine.documentLifecycleControl().incarnationId()
        self.session = session
        self.engine = engine
        self.packagePath = packagePath
    }

    private func validateBinding(changingHistory: Bool = false) throws {
        let current = engine.documentLifecycleControl()
        guard !current.isClosed(), current.incarnationId() == incarnation else {
            throw AgentRunnerError.wrongDocument
        }
        if changingHistory, let chat = document?.activeChat,
           chat.busy || chat.loadingHistory || chat.hasInFlightEffect {
            throw AgentRunnerError.busy
        }
    }

    private var service: ConversationService { session.service }
    private var documentID: String { engine.documentId() }

    /// The document session's store; nil when this map has no history yet. The
    /// document's `DocumentConversationSession` opens and reconciles it once per
    /// document id, so showing the sheet again never interrupts a run or expires a
    /// current approval. Opening never resumes anything (`EffectReconciler`).
    /// Reconciliation uses the revision the map was opened at (recorded by
    /// `MapDocument.read(from:)`), not `engine.revision()` now: the revision passed
    /// here counts only for an untitled map, which has no earlier history.
    private func currentStore() throws -> ConversationStore? {
        #if DEBUG
        // Native checks only (`-SeedConversationHistory YES`): no chat UI writes
        // history yet (#45/#329), so this gives the sheet one sample conversation.
        if !service.hasStore(documentID: documentID), UserDefaults.standard.bool(forKey: "SeedConversationHistory") {
            try seedSample()
        }
        #endif
        return try session.store(documentID: documentID, parentDocumentID: engine.parentDocumentId(),
                                 currentRevision: engine.revision(), packagePath: packagePath())
    }

    #if DEBUG
    private func seedSample() throws {
        guard let store = try session.store(documentID: documentID, parentDocumentID: engine.parentDocumentId(),
                                            currentRevision: engine.revision(), packagePath: packagePath(),
                                            create: true) else { return }
        let model = ModelIdentity(reference: ModelReference(kind: .system, repo: "apple.system.default"),
                                  runtime: ProviderRuntime.foundationModels)
        let conversation = try store.createConversation(title: "Sample conversation (debug seed)")
        let run = try store.beginRun(conversationID: conversation, model: model, goal: "Check the history sheet",
                                     baseRevision: engine.revision())
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .userPrompt,
                                           text: "How many layers does this map have?"))
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .toolCall,
                                           operationKey: OperationKey(runID: run, index: 1),
                                           capabilityID: "layer.tree.list", payload: .bounded("{}", limit: 8192)))
        try store.endRun(run, state: .completed, finalRevision: engine.revision(), transcript: nil)
    }
    #endif

    // MARK: Backend

    func load() throws -> ConversationHistorySnapshot {
        try validateBinding()
        let store = try currentStore()
        let rows = (store?.conversations() ?? []).map {
            ConversationHistoryRow(id: $0.id, title: $0.title.isEmpty ? "Untitled conversation" : $0.title,
                                   createdAt: $0.createdAt, updatedAt: $0.updatedAt, runCount: $0.runCount,
                                   bytes: $0.bytes)
        }
        let parent = engine.parentDocumentId()
        return ConversationHistorySnapshot(rows: rows, documentBytes: store?.bytesOnDisk() ?? 0,
                                           totalBytes: service.totalBytes(), retentionDays: service.retention.days,
                                           parentHasHistory: parent.map { service.hasStore(documentID: $0) } ?? false)
    }

    func remove(_ id: UUID) throws {
        try validateBinding(changingHistory: true)
        guard let store = try currentStore() else { return }
        try store.removeConversation(id)
        document?.activeChat?.historyRemoved(id)
        MapDocument.historyDeleted(documentID: documentID, conversation: id, excluding: document)
    }

    /// Deletes the files without opening them, so it also clears a history that
    /// cannot be read (damaged, or from a newer app).
    func removeAll() throws {
        try validateBinding(changingHistory: true)
        session.forget()
        try service.remove(documentID: documentID)
        document?.activeChat?.historyRemoved(nil)
        MapDocument.historyDeleted(documentID: documentID, conversation: nil, excluding: document)
    }

    func export(_ id: UUID?, to url: URL) throws {
        try validateBinding()
        try service.exportHistory(documentID: documentID, conversationID: id, to: url)
    }

    func exportDiagnostics(to url: URL) throws {
        try validateBinding()
        let info = Bundle.main.infoDictionary
        let host = [
            "os": ProcessInfo.processInfo.operatingSystemVersionString,
            "app": "\(info?["CFBundleShortVersionString"] as? String ?? "?") (\(info?["CFBundleVersion"] as? String ?? "?"))",
        ]
        try DiagnosticsExport.write(service: service, documentID: documentID, host: host, to: url)
    }

    func setRetention(days: Int?) throws {
        try validateBinding(changingHistory: true)
        var policy = service.retention
        policy.days = days
        try service.setRetention(policy)
    }

    func importFromParent() async throws -> Int {
        try validateBinding(changingHistory: true)
        // Capture actual native intent before any await or Session read. New UI
        // starts remain held until the real off-main store transaction finishes.
        let captured = engine.documentLifecycleControl()
        guard !captured.isClosed() else { throw CocoaError(.fileNoSuchFile) }
        let target = captured.documentId(); let incarnation = captured.incarnationId()
        let activity = AgentNativePreparationActivity.shared
        let ticket = activity.beginHistoryImport(documentID: target)
        defer { activity.finishHistoryImport(documentID: target, id: ticket) }
        MapDocument.stopChatsForNativeActivity(documentID: target)
        let engine = engine; let service = service
        return try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Result(catching: {
                    let info = engine.documentInfo()
                    let current = engine.documentLifecycleControl()
                    guard !current.isClosed(), current.documentId() == target,
                          current.incarnationId() == incarnation, info.documentId == target else {
                        throw CocoaError(.fileNoSuchFile)
                    }
                    guard let parent = info.parentDocumentId else { return 0 }
                    return try service.importHistory(from: parent, into: target)
                }))
            }
        }
    }

    // MARK: Panels and confirmations

    private var window: NSWindow? { host?.view.window }

    func confirmDelete(_ row: ConversationHistoryRow) {
        confirm(title: ConversationHistoryModel.deleteOneTitle(row), message: ConversationHistoryModel.deleteOneConsequence,
                button: "Delete") { [weak self] in self?.model?.delete(row) }
    }

    func confirmDeleteAll() {
        confirm(title: ConversationHistoryModel.deleteAllTitle,
                message: model?.deleteAllConsequence ?? ConversationHistoryModel.deleteAllConsequence,
                button: "Delete All") { [weak self] in self?.model?.deleteAll() }
    }

    func confirmImport() {
        confirm(title: "Import history from the original map?", message: ConversationHistoryModel.importConsequence,
                button: "Import", destructive: false) { [weak self] in self?.model?.importFromParent() }
    }

    func confirmRetention(_ choice: HistoryRetentionChoice) {
        guard let model else { return }
        switch model.reviewRetention(choice) {
        case .skip: return
        case .confirm:
            confirm(title: "Shorten history for all maps?", message: ConversationHistoryModel.retentionConsequence(choice),
                    button: "Apply to All Maps") { [weak model] in model?.setRetention(choice) }
        case .apply: model.setRetention(choice)
        }
    }

    func chooseLocation(for review: ConversationExportReview) {
        let name = review.scope == .diagnostics ? "Better Cartography diagnostics.jsonl" : "Conversation history.json"
        save(name: name, type: .json) { [weak self] url in
            self?.model?.saveReviewed(review, to: url)
        }
    }

    func close() {
        host?.dismiss(nil)
    }

    private func confirm(title: String, message: String, button: String, destructive: Bool = true,
                         action: @escaping @MainActor () -> Void) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        let confirm = alert.addButton(withTitle: button)
        confirm.hasDestructiveAction = destructive
        let cancel = alert.addButton(withTitle: "Cancel")
        if destructive {
            confirm.keyEquivalent = ""
            cancel.keyEquivalent = "\r"
        }
        let handler: (NSApplication.ModalResponse) -> Void = { response in
            if response == .alertFirstButtonReturn { MainActor.assumeIsolated { action() } }
        }
        if let window { alert.beginSheetModal(for: window, completionHandler: handler) } else { handler(alert.runModal()) }
    }

    private func save(name: String, type: UTType, action: @escaping @MainActor (URL) -> Void) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = name
        panel.allowedContentTypes = [type]
        panel.canCreateDirectories = true
        let handler: (NSApplication.ModalResponse) -> Void = { response in
            guard response == .OK, let url = panel.url else { return }
            MainActor.assumeIsolated { action(url) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: handler) } else { handler(panel.runModal()) }
    }
}
