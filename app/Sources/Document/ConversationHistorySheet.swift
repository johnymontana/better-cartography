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

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Conversation History").font(.headline)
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
                                                                 set: { model.setRetention($0) })) {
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
                Button("Export…") { controller.export(model.selectedRow) }
                    .disabled(model.rows.isEmpty)
                    .help(ConversationHistoryModel.exportConsequence)
                Button("Delete…") { if let row = model.selectedRow { controller.confirmDelete(row) } }
                    .disabled(model.selectedRow == nil)
                Button("Delete All…") { controller.confirmDeleteAll() }
                    .disabled(!model.canDeleteAll)
                    .help(model.deleteAllConsequence)
                Button("Export Diagnostics…") { controller.exportDiagnostics() }
                    .help(ConversationHistoryModel.diagnosticsConsequence)
                Spacer()
                Button("Done") { controller.close() }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(minWidth: 620)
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

    init(session: DocumentConversationSession, engine: Engine, packagePath: @escaping () -> String?) {
        self.session = session
        self.engine = engine
        self.packagePath = packagePath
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
        guard let store = try currentStore() else { return }
        try store.removeConversation(id)
    }

    /// Clears only settled history whose bound facts can be read. Unknown
    /// constraint state remains intact for recovery, including newer schemas.
    func removeAll() throws {
        try service.remove(documentID: documentID)
        session.forget()
    }

    func export(_ id: UUID?, to url: URL) throws {
        try service.exportHistory(documentID: documentID, conversationID: id, to: url)
    }

    func exportDiagnostics(to url: URL) throws {
        let info = Bundle.main.infoDictionary
        let host = [
            "os": ProcessInfo.processInfo.operatingSystemVersionString,
            "app": "\(info?["CFBundleShortVersionString"] as? String ?? "?") (\(info?["CFBundleVersion"] as? String ?? "?"))",
        ]
        try DiagnosticsExport.write(service: service, documentID: documentID, host: host, to: url)
    }

    func setRetention(days: Int?) throws -> String? {
        var policy = service.retention
        policy.days = days
        let report = try service.setRetention(policy)
        return report.pruningDiagnostic.map { "Retention setting saved, but pruning did not finish: " + $0 }
    }

    func importFromParent() async throws -> Int {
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

    func export(_ row: ConversationHistoryRow?) {
        let name = row.map { "\($0.title) history.json" } ?? "Conversation history.json"
        save(name: name, type: .json) { [weak self] url in self?.model?.export(row?.id, to: url) }
    }

    func exportDiagnostics() {
        save(name: "Better Cartography diagnostics.jsonl", type: .json) { [weak self] url in
            self?.model?.exportDiagnostics(to: url)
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
        alert.addButton(withTitle: "Cancel")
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
