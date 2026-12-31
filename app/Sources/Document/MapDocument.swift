// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import Synchronization
import UniformTypeIdentifiers

extension UTType {
    static let bcartoProject = UTType(exportedAs: "com.bettercartography.bcarto.project")
}

/// One `.bcarto` package. The engine owns the project model and its undo
/// history; this class adapts it to `NSDocument`.
///
/// Database handling: `NSDocument` writes packages atomically, which would
/// swap the on-disk `data.duckdb` out from under an open connection. So the
/// engine works on a copy in a per-document temporary directory and exports
/// it into the package on every save (ADR 0003).
class MapDocument: DraftAwareDocument {
    let engine: Engine
    /// Set only while opening the packaged sample. Never infer provenance
    /// from the filename, visible layer names or text in a user document.
    @MainActor var sampleNotices: (incarnation: UUID, sources: [String: SourceNotice])?
    @MainActor private(set) lazy var printInspections = PrintInspections()
    @MainActor private(set) lazy var printReview = PrintPreflightReview()
    @MainActor private(set) lazy var proof = LayoutProof(engine: engine)
    @MainActor lazy var linkedImages = LinkedImageCoordinator(document: self)
    nonisolated private let nativeHistory = NativeDocumentHistory()
    @MainActor private var nativeUndoTargets: [String: NativeHistoryUndoTarget] = [:]
    @MainActor private var nativeRedoSteps: Set<String> = []
    @MainActor private var nativeRefreshTask: Task<Void, Never>?
    @MainActor private var nativeRefreshGeneration: UInt64 = 0
    @MainActor private lazy var nativeUndoManager: NativeDocumentUndoManager = {
        let manager = NativeDocumentUndoManager()
        manager.document = self
        return manager
    }()
    override var undoManager: UndoManager? {
        get { nativeUndoManager }
        set { super.undoManager = newValue }
    }

    /// The identity each save writes (#496).
    private let identitySaves = DocumentIdentitySaves()
    nonisolated private let identityRegistry: DocumentFileIdentityRegistry
    nonisolated private let preparedWrites = DocumentPreparedWrites()
    nonisolated private let openingPublication = Mutex<DocumentFileIdentityRegistry.Publication?>(nil)
    @MainActor lazy var state = DocumentState()
    @MainActor lazy var terrainRequests = DocumentRequests()
    /// Relink… and Copy into Map preparations by layer id (#318). Strong:
    /// `terrainRequests` only tracks them weakly for cancel and close.
    @MainActor var terrainSourceRequests: [String: MetadataRequest] = [:]
    /// Bounded UI presentation of reconciled receipts; never a history authority.
    @MainActor lazy var inspectorHistory = MapHistoryPresentation()
    /// Pushes the selection and view into the engine as host context (#323).
    @MainActor private lazy var hostContextSync = HostContextSync(state: state, engine: engine)

    /// Only one clipboard render at a time; closing the document discards
    /// its result even if the engine is still finishing the render.
    private var copySVGTask: Task<Void, Never>?
    /// This engine's connection to the process's resource coordinator (#325): job
    /// admission and job events. Detached on close.
    @MainActor private var jobBridge: EngineJobBridge?
    @MainActor private var nativeHostAdapter: DocumentNativeHostAdapter?
    @MainActor private var nativeHostIncarnation: String?
    @MainActor private var nativeHostPreparation: (id: UUID, incarnation: String, task: Task<NativeHostRouter, Error>)?
    @MainActor private var nativeHostClosed = false
    @MainActor private var agentChat: AgentChatModel?
    @MainActor lazy var proposalModel = AgentProposalModel(document: self)
    @MainActor lazy var titlePreview = AgentProposalModel(document: self)
    /// The assistant's catalog plan card (#362).
    @MainActor lazy var catalogPlanProposal = CatalogPlanProposal(document: self)
    /// Catalog acquisition jobs for the toolbar pill and job card (#336).
    @MainActor lazy var studioActivity = StudioActivity(document: self)
    @MainActor lazy var catalogJobs = CatalogJobModel(document: self)
    /// Native job and review callbacks must never create a chat session.
    @MainActor var activeChat: AgentChatModel? { agentChat }
    @MainActor var chatModel: AgentChatModel {
        if let agentChat { return agentChat }
        let chat = AgentChatModel(backend: NativeAgentChatBackend.product(document: self))
        agentChat = chat
        return chat
    }
    @MainActor var agentJobBridge: EngineJobBridge? { jobBridge }
    #if DEBUG
    /// Isolated native tests use an actual Runner/Engine with a scripted SDK
    /// provider. This neither changes process model selection nor run authority.
    @MainActor func installChatPresentationForTesting(_ model: AgentChatModel) -> Bool {
        guard model.documentID == engine.documentLifecycleControl().documentId() else { return false }
        agentChat = model; return true
    }
    #endif
    @MainActor static func historyDeleted(documentID: String, conversation: UUID?, excluding owner: MapDocument? = nil) {
        for case let document as MapDocument in NSDocumentController.shared.documents {
            guard document !== owner else { continue }
            let accepted = document.engine.documentLifecycleControl()
            guard !accepted.isClosed(), accepted.documentId() == documentID else { continue }
            document.agentChat?.historyDeleted(conversation)
        }
    }

    /// Stop every native panel sharing the actual history UUID before a write.
    /// Same-package windows have distinct controls but share this history store.
    @MainActor static func stopChatsForNativeActivity(documentID: String? = nil) {
        for case let document as MapDocument in NSDocumentController.shared.documents {
            let accepted = document.engine.documentLifecycleControl()
            guard !accepted.isClosed(), documentID == nil || accepted.documentId() == documentID else { continue }
            document.agentChat?.stop()
        }
    }
    /// The agent client retains this document-specific adapter and its router.
    /// No active-window lookup is involved in a tool call or continuation.
    @MainActor func nativeAgentHost() throws -> DocumentNativeHostAdapter {
        guard !nativeHostClosed else { throw CocoaError(.fileNoSuchFile) }
        let lifecycle = engine.documentLifecycleControl()
        guard !lifecycle.isClosed() else { throw CocoaError(.fileNoSuchFile) }
        if let nativeHostAdapter, nativeHostIncarnation == lifecycle.incarnationId(),
           nativeHostAdapter.router.boundDocumentID == lifecycle.documentId() { return nativeHostAdapter }
        // The production chat waits asynchronously. A synchronous native caller
        // cannot construct a second router while that same preparation is active.
        guard nativeHostPreparation == nil else { throw AgentRunnerError.busy }
        nativeHostAdapter?.close()
        let adapter = try DocumentNativeHostAdapter(document: self)
        nativeHostAdapter = adapter
        nativeHostIncarnation = lifecycle.incarnationId()
        return adapter
    }

    /// Session-backed router construction runs off MainActor. One pending task
    /// per document prevents redundant default bindings and keeps Stop available.
    @MainActor func prepareNativeAgentHost(expectedIncarnation: String) async throws -> DocumentNativeHostAdapter {
        while true {
            let lifecycle = engine.documentLifecycleControl()
            guard !nativeHostClosed, !lifecycle.isClosed(),
                  lifecycle.incarnationId() == expectedIncarnation else { throw AgentRunnerError.wrongDocument }
            if let nativeHostAdapter, nativeHostIncarnation == expectedIncarnation,
               nativeHostAdapter.router.boundDocumentID == lifecycle.documentId() { return nativeHostAdapter }
            let pending: (id: UUID, incarnation: String, task: Task<NativeHostRouter, Error>)
            if let existing = nativeHostPreparation { pending = existing }
            else {
                nativeHostAdapter?.close(); nativeHostAdapter = nil
                let preparingEngine = engine
                pending = (UUID(), expectedIncarnation, Task {
                    try await withCheckedThrowingContinuation { continuation in
                        DispatchQueue.global(qos: .userInitiated).async {
                            continuation.resume(with: Result(catching: { try NativeHostRouter(engine: preparingEngine, modelAdapter: ModelHostAdapter(management: AgentResources.modelManagement())) }))
                        }
                    }
                })
                nativeHostPreparation = pending
            }
            let router: NativeHostRouter
            do { router = try await pending.task.value }
            catch {
                if nativeHostPreparation?.id == pending.id { nativeHostPreparation = nil }
                throw error
            }
            if nativeHostPreparation?.id == pending.id { nativeHostPreparation = nil }
            let current = engine.documentLifecycleControl()
            guard !nativeHostClosed, !current.isClosed(), current.incarnationId() == expectedIncarnation else {
                // No request was issued through this unadopted router. Drop it;
                // close() would invalidate whichever incarnation it captured.
                throw AgentRunnerError.wrongDocument
            }
            if pending.incarnation != expectedIncarnation { continue }
            if let nativeHostAdapter, nativeHostIncarnation == expectedIncarnation { return nativeHostAdapter }
            guard router.boundDocumentID == current.documentId() else { throw AgentRunnerError.wrongDocument }
            let adapter = DocumentNativeHostAdapter(document: self, router: router)
            nativeHostAdapter = adapter; nativeHostIncarnation = expectedIncarnation
            return adapter
        }
    }
    nonisolated override var fileURL: URL? {
        get { super.fileURL }
        set {
            super.fileURL = newValue
            try? engine.setDocumentPackageLocation(path: newValue?.path)
        }
    }

    // NSDocument's inherited URL initializer invokes this through Objective-C
    // on its opening queue. An implicit Swift initializer acquires MainActor
    // isolation and traps there, even when read(from:) is nonisolated.
    nonisolated override convenience init() {
        self.init(identityRegistry: .app)
    }

    nonisolated init(identityRegistry: DocumentFileIdentityRegistry) {
        let documentEngine = Engine()
        engine = documentEngine
        self.identityRegistry = identityRegistry
        conversationSession = DocumentConversationSession(service: .app, jobs: EngineJobOutcomeSource(engine: documentEngine))
        // macOS 27's SDK annotates NSDocument's class MainActor but documents
        // this initializer on the concurrent opening queue (NSDocument.h).
        // Keep this audited boundary nonisolated despite its SDK warning.
        super.init()
        // Engine() creates the project; lazy UI helpers remain untouched.
        // Journal this document's jobs where `carto job list` reads them
        // (#538): the engine's default root, kept for every later session.
        engine.setJobJournalDirectory(path: nil)
        nativeHistory.attach(self)
        engine.setNativeHistoryObserver(observer: nativeHistory)
    }

    nonisolated override class func canConcurrentlyReadDocuments(ofType typeName: String) -> Bool {
        typeName == "com.bettercartography.bcarto.project"
    }

    override class var autosavesInPlace: Bool { true }

    override func makeWindowControllers() {
        state.refresh(from: engine)
        markMigratedDocumentEdited()
        hostContextSync.start()
        linkedImages.start()
        if jobBridge == nil { jobBridge = AgentResources.coordinator.attach(to: engine) }
        studioActivity.attach()
        addWindowController(MapWindowController(document: self))
        #if DEBUG
        ProviderProbe.runIfRequested(engine: engine)
        DebugCatalogFixture.apply(to: engine)
        #endif
    }

    override func finishPendingDocumentEditPreflight() throws {
        let current = engine.documentLifecycleControl()
        nativeHistory.adopt(current.takeHistoryReceipts(), from: current)
        nativeHistory.consume()
        if try engine.endTerrainComparisons() { state.refresh(from: engine) }
    }

    override func close() {
        close(using:engine.documentLifecycleControl())
    }
    func close(using lifecycle:DocumentLifecycleControl) {
        lifecycle.invalidate()
        nativeUndoManager.closeAdmissions()
        agentChat?.invalidate(closing: true)
        proposalModel.invalidate()
        titlePreview.invalidate()
        catalogPlanProposal.invalidate()
        nativeHostClosed = true
        nativeHostAdapter?.close()
        terrainRequests.close()
        // UI retirement cannot run draft callbacks which acquire Engine.session.
        // The captured closed epoch owns authoring teardown on the worker below.
        terrainEdits.cancelAll(discardNative: false)
        pendingEdits.cancelAll()
        let closingEngine=engine
        DispatchQueue.global(qos:.utility).async { _ = closingEngine.closeAgentDocumentResources(control:lifecycle) }
        copySVGTask?.cancel()
        linkedImages.stop()
        hostContextSync.stop()
        studioActivity.detach()
        jobBridge?.detach()
        jobBridge = nil
        super.close()
    }

    // MARK: - Package I/O

    // URL callbacks avoid FileWrapper materializing multi-gigabyte terrain data.
    // The session privately owns its database and managed files after a read.
    nonisolated override func read(from url: URL, ofType typeName: String) throws {
        try readPackage(from: url, template: bc_readingSnapshot)
    }

    /// A bundled template is read privately, then its loader forks in memory
    /// before presentation. It must never claim or rewrite an editable package.
    nonisolated func readTemplate(from url: URL, ofType typeName: String) throws {
        try readPackage(from: url, template: true)
    }

    private nonisolated func readPackage(from url: URL, template: Bool) throws {
        guard nativeSaveOwnership.beginReplacement() else {
            throw NSError(domain:"BetterCartography.NativeHost",code:2,userInfo:[NSLocalizedDescriptionKey:"A native save is still in flight; wait for its actual callback before replacing the document."])
        }
        defer { nativeSaveOwnership.finishReplacement() }
        do {
            if template {
                try DocumentPackageIO.read(engine: engine, from: url)
                openingPublication.withLock { $0 = nil }
            } else {
                let publication = try identityRegistry.read(engine: engine, from: url)
                openingPublication.withLock { $0 = publication }
            }
        } catch { throw DocumentReadError.adapt(error) }
        // Reconciliation compares effects with this revision, however late the
        // history store is first opened (#324).
        // A re-read (revert, a restored version) while the history is open starts
        // a new session in it.
        conversationSession.documentOpened(documentID: engine.documentId(), revision: engine.revision(),
                                           packagePath: url.path)
        documentModelDidRead()
        if !template, engine.documentInfo().migratedFromSchema != nil { recordDocumentModelMigration() }
        nativeHistory.didRead()
    }

    nonisolated override func bc_didInitializeContents() {
        let publication = openingPublication.withLock { value in
            defer { value = nil }
            return value
        }
        // NSDocument captures its modification date before read(from:). A
        // durable identity fork is our own atomic write during that read.
        // Acknowledge only its exact publication after AppKit installs the
        // original baseline; later external changes retain native conflict UI.
        if let publication,
           let date = publication.correctedModificationDate(replacing: fileModificationDate, at: fileURL) {
            fileModificationDate = date
        }
    }

    private nonisolated let nativeSaveOwnership = NativeDocumentSaveOwnership()

    func beginNativeDocumentReplacement() -> Bool { nativeSaveOwnership.beginReplacement() }
    func finishNativeDocumentReplacement() { nativeSaveOwnership.finishReplacement() }

    // DraftAwareDocument flushes terrain comparison and pending edits before
    // calling AppKit. Do not enter that synchronous engine path while a
    // print inspection owns the session lock. Keep the original callback.
    override func autosave(withImplicitCancellability cancellable: Bool,
                           completionHandler: @escaping (Error?) -> Void) {
        let owner = engine.documentLifecycleControl()
        if printInspections.afterReading({ [self] in
            guard !owner.isClosed() else { completionHandler(CocoaError(.userCancelled)); return }
            autosave(withImplicitCancellability: cancellable, completionHandler: completionHandler)
        }) { return }
        super.autosave(withImplicitCancellability: cancellable, completionHandler: completionHandler)
    }

    override func autosave(withDelegate delegate: Any?, didAutosave selector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        let owner = engine.documentLifecycleControl()
        if printInspections.afterReading({ [self] in
            guard !owner.isClosed() else {
                if let delegate { BCNotifyDocumentCloseDelegate(self, delegate, selector, contextInfo, false) }
                return
            }
            autosave(withDelegate: delegate, didAutosave: selector, contextInfo: contextInfo)
        }) { return }
        super.autosave(withDelegate: delegate, didAutosave: selector, contextInfo: contextInfo)
    }

    override func save(to url: URL, ofType typeName: String,
                       for saveOperation: NSDocument.SaveOperationType,
                       completionHandler: @escaping (Error?) -> Void) {
        if saveOperation == .autosaveInPlaceOperation || saveOperation == .autosaveElsewhereOperation || saveOperation == .autosaveAsOperation {
            let owner = engine.documentLifecycleControl()
            if printInspections.afterReading({ [self] in
                guard !owner.isClosed() else { completionHandler(CocoaError(.userCancelled)); return }
                save(to: url, ofType: typeName, for: saveOperation, completionHandler: completionHandler)
            }) { return }
        }
        saveWithReceipt(to: url, ofType: typeName, for: saveOperation) { _, error in completionHandler(error) }
    }

    /// The exact immutable metadata written by this NSDocument invocation,
    /// captured before the engine can advance or open another document.
    func saveWithReceipt(to url: URL, ofType typeName: String,
                         for saveOperation: NSDocument.SaveOperationType,
                         nativeBinding: NativeDocumentSaveBinding? = nil,
                         completionHandler: @escaping (NativeDocumentSaveReceipt?, Error?) -> Void) {
        guard nativeSaveOwnership.begin(nativeBinding) else {
            completionHandler(nil, NSError(domain:"BetterCartography.NativeHost",code:1,userInfo:[NSLocalizedDescriptionKey:"Another document save is still in flight; wait for its actual callback."]))
            return
        }
        let saveOwnership = nativeSaveOwnership
        // A copy gets its own identity, adopted only once a Save As
        // succeeded (#496, #324; DocumentIdentitySaves).
        if saveOperation == .saveAsOperation, fileURL != nil, let review = agentChat?.workflow {
            agentChat?.stopWorkflow(review.id, document: self)
        }
        identitySaves.willSave(saveOperation, hasSavedLocation: fileURL != nil)
        let conversationSession = conversationSession
        super.save(to: url, ofType: typeName, for: saveOperation) { [weak self] error in
            // Records the save in this map's conversation history, if it has one, so
            // a later reopening can prove which agent effects reached the file. Off
            // the main actor: it may open the history store.
            defer { saveOwnership.finish(native: nativeBinding != nil) }
            let written = conversationSession.takeWrittenSave()
            let receipt = error == nil ? written.map { NativeDocumentSaveReceipt(documentID: $0.documentID, revision: $0.revision, path: url.path) } : nil
            if let written, error == nil {
                Task.detached(priority: .utility) {
                    conversationSession.recordSave(documentID: written.documentID, revision: written.revision,
                                                   packagePath: url.path)
                }
            }
            MainActor.assumeIsolated {
                if let self, self.identitySaves.didSave(saveOperation, error: error, engine: self.engine) {
                    self.proof.remember()
                    self.state.refresh(from: self.engine)
                    self.refreshStudioBinding()
                }
                if error == nil { self?.agentChat?.refreshDocumentName() }
            }
            completionHandler(receipt, error)
        }
    }

    /// Rebind existing presentation even with the inspector parked. Never
    /// create a chat or a provider as a side effect of file operations.
    private func refreshStudioBinding() {
        terrainRequests.cancelAll()
        copySVGTask?.cancel()
        agentChat?.refreshBinding()
        proposalModel.refreshBinding()
        catalogPlanProposal.invalidate()
    }

    /// A duplicate is a new document: it gets its own identity, this one's
    /// becoming its parent (#496).
    override func duplicate() throws -> NSDocument {
        let copy = try super.duplicate()
        if let copy = copy as? MapDocument {
            if DocumentIdentitySaves.didDuplicate(copy.engine, of: engine) {
                let sourceFolders = try copy.engine.preparePackageWrite().catalogFolderBookmarks()
                try LinkedImageGrantStore.catalogFolders.copyGrants(sourceFolders, from: engine.documentId(),
                                                                  to: copy.engine.documentId())
                let inventory = try LinkedImageInventory.read(copy.engine)
                try linkedImages.store.copyGrants(inventory.links.map(\.bookmark),
                                                 from: engine.documentId(), to: inventory.documentId)
            }
            copy.state.refresh(from: copy.engine)
        }
        return copy
    }

    nonisolated override func write(to url: URL, ofType typeName: String,
                                    for saveOperation: NSDocument.SaveOperationType,
                                    originalContentsURL original: URL?) throws {
        let contents = try preparedWrites.current() ?? identitySaves.contents(for: saveOperation, engine: engine, nativeBinding: nativeSaveOwnership.binding(for:saveOperation))
        // Everything after this point uses only immutable metadata/file leases.
        // Never dispatch synchronously to MainActor from a document writer.
        unblockUserInteraction()
        try DocumentPackageIO.write(contents: contents, to: url, original: original)
        // The revision this package holds, for the conversation history's record of
        // saves; `save(to:)` confirms it once the save succeeded (#324). A Save To
        // writes a copy, and an autosave elsewhere a temporary one, not this document.
        if saveOperation != .saveToOperation, saveOperation != .autosaveElsewhereOperation {
            conversationSession.documentWritten(documentID: contents.documentId(), revision: contents.revision())
        }
    }

    nonisolated override func writeSafely(to url: URL, ofType typeName: String,
                                          for saveOperation: NSDocument.SaveOperationType) throws {
        let contents = try {
            let autosave = saveOperation == .autosaveInPlaceOperation || saveOperation == .autosaveElsewhereOperation
            let wait = autosave ? PageExportTiming.start("Autosave snapshot wait") : nil
            defer { if let wait { PageExportTiming.end("Autosave snapshot wait", wait) } }
            return try identitySaves.contents(for: saveOperation, engine: engine,
                                              nativeBinding: nativeSaveOwnership.binding(for: saveOperation))
        }()
        // The snapshot is complete. Never leave UI blocked while another
        // process is registering a large Finder copy under the claim lock.
        unblockUserInteraction()
        try preparedWrites.withContents(contents) {
            if saveOperation == .autosaveElsewhereOperation {
                try super.writeSafely(to: url, ofType: typeName, for: saveOperation)
            } else {
                try identityRegistry.withPublishedWrite(documentID: contents.documentId(), at: url) {
                    try super.writeSafely(to: url, ofType: typeName, for: saveOperation)
                }
            }
        }
    }

    override func canAsynchronouslyWrite(to url: URL, ofType typeName: String,
                                         for saveOperation: NSDocument.SaveOperationType) -> Bool { true }

    override func revert(toContentsOf url: URL, ofType typeName: String) throws {
        try super.revert(toContentsOf: url, ofType: typeName)
        refreshStudioBinding()
        proof.restore()
        // super.revert cleared AppKit's change count, and its read ran as a
        // snapshot read (bc_readingSnapshot), which readPackage does not mark:
        // a migrated reload still needs a save for its identity to reach disk.
        markMigratedDocumentEdited(recordingModel: true)
        state.refresh(from: engine)
    }

    /// Title-bar Edited state and autosave scheduling for a document read from
    /// a package older than schema 5 (#521). An ordinary open marked the model
    /// ledger in readPackage; Revert marks it here.
    private func markMigratedDocumentEdited(recordingModel: Bool = false) {
        guard engine.documentInfo().migratedFromSchema != nil else { return }
        if recordingModel { recordDocumentModelMigration() }
        updateChangeCount(.changeDone)
    }

    // MARK: - Actions

    @IBAction func importData(_ sender: Any?) {
        chooseLocalInput(inspect: false)
    }

    /// File › Import Symbol…: copy SVG symbols and PNG pattern tiles into
    /// the map's assets, where marker and pattern layers draw them. Not
    /// undoable (the style that uses a symbol is); marks the document edited
    /// so the package is saved with it.
    @IBAction func importSymbol(_ sender: Any?) {
        let panel = NSOpenPanel()
        panel.title = "Import Symbol"
        panel.message = "Add SVG markers or PNG pattern tiles to this document. Duplicate filenames receive a number. Import cannot be undone. To edit SVG objects on a page, choose Import Editable SVG instead."
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.svg, .png]
        guard panel.runModal() == .OK else { return }
        var names: [String] = []
        var renamed: [String] = []
        for url in panel.urls {
            do {
                let stored = try engine.importAsset(path: url.path)
                names.append(stored)
                if stored != url.lastPathComponent { renamed.append("\(url.lastPathComponent) → \(stored)") }
            } catch {
                presentEngineError(error, title: "“\(url.lastPathComponent)” couldn’t be imported.")
            }
        }
        guard !names.isEmpty else { return }
        markDocumentNonUndoableChange()
        let alert = NSAlert()
        alert.messageText = names.count == 1 ? "Imported “\(names[0])”" : "Imported \(names.count) symbols"
        alert.informativeText = "Add a Pattern symbol layer and enter the imported file name. "
            + "SVG files can also be used in SVG marker layers."
        if !renamed.isEmpty {
            alert.informativeText += "\n\nSaved names\n" + renamed.joined(separator: "\n")
        }
        if let window = windowForSheet {
            alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
    }

    /// Add a layer for the file: the engine tells a raster (read in place,
    /// by its path) from vector data (copied into the project database).
    @discardableResult
    func importFile(at url: URL) -> Bool {
        if Self.requiresImportReview(url) {
            inspectLocalFile(url)
            return false
        }
        do {
            let admission = try beginNativeEngineEdit()
            defer { admission.finish() }
            let layer = try engine.importFile(path: url.path, name: nil)
            registerEngineUndo(actionName: "Import “\(layer.name)”")
            changed()
            return true
        } catch {
            presentEngineError(error, title: "Couldn’t import “\(url.lastPathComponent)”.")
            return false
        }
    }

    /// Mirror one engine history step into `NSUndoManager`, so Edit › Undo,
    /// the dirty dot and autosave all work.
    /// Begin before any native engine edit and retain through its actual Undo
    /// registration. This cached admission never acquires Engine.session.
    func beginNativeEngineEdit(expectedHistory: DocumentLifecycleControl? = nil) throws -> NativeEditAdmission {
        let current = engine.documentLifecycleControl()
        if let expectedHistory, !current.sharesHistoryWith(other: expectedHistory) {
            throw EngineError.Failed(message: "This native Undo step belongs to a replaced map")
        }
        return try beginNativeEngineEdit(in: current)
    }

    /// A draft bound to an incarnation gets its commit permit from that exact
    /// owner, even if the engine is replaced while the draft is on screen.
    func beginNativeEngineEdit(in owner: DocumentLifecycleControl) throws -> NativeEditAdmission {
        let admission = try owner.beginNativeEdit()
        nativeHistory.adopt(admission.takePriorReceipts(), from: owner)
        nativeHistory.consume()
        return admission
    }

    func synchronizeAgentContext(attachSelection: Bool = true) async throws {
        let current = engine.documentLifecycleControl()
        nativeHistory.adopt(current.takeHistoryReceipts(), from: current)
        nativeHistory.consume()
        while let refresh = nativeRefreshTask { await refresh.value }
        guard !current.isClosed(), current.incarnationId() == engine.documentLifecycleControl().incarnationId() else { throw CancellationError() }
        try await hostContextSync.flush(attachSelection: attachSelection)
    }

    /// See `HostContextSync.agentSetSelection`.
    func agentSetHostSelection() { hostContextSync.agentSetSelection() }

    func consumeNativeHistory() { nativeHistory.consume() }

    func registerEngineUndo(actionName: String, changesSchema: Bool = false) {
        let current = engine.documentLifecycleControl()
        nativeHistory.adopt(current.takeHistoryReceipts(), from: current)
        nativeHistory.consume(manualActionName: actionName, changesSchema: changesSchema)
    }

    // The observer can deliver a receipt before the async Apply returns.
    // Identify just that operation without changing authorship or other edits.
    var pendingTitleOperation: String?

    func registerNativeHistoryStep(_ step: String, actionName: String, changesSchema: Bool, independent: Bool, history: DocumentLifecycleControl) {
        let target = NativeHistoryUndoTarget(document: self, step: step, actionName: actionName, changesSchema: changesSchema, history: history)
        nativeUndoTargets[step] = target
        let register = {
            self.registerDocumentUndo(actionName: actionName) { manager in
                manager.registerUndo(withTarget: target) { target in target.invoke(undo: true) }
            }
        }
        if independent { nativeUndoManager.registerIndependentUnit(register) } else { register() }
    }

    func traverseNativeHistory(_ step: String, actionName: String, changesSchema: Bool, undo: Bool, history: DocumentLifecycleControl) {
        do {
            let admission = try beginNativeEngineEdit(expectedHistory: history)
            defer { admission.finish() }
            try engine.setTerrainWritable(writable: !isLocked)
            let result = undo ? try engine.undoNativeStep(admission: admission, stepId: step)
                              : try engine.redoNativeStep(admission: admission, stepId: step)
            guard result != nil else { return }
            // The synchronous refresh below must see this traversal's facets.
            // Otherwise the table can discard valid IDs before the observer's
            // asynchronous refresh. Only .added receipts register new steps.
            let current = engine.documentLifecycleControl()
            nativeHistory.adopt(current.takeHistoryReceipts(), from: current)
            nativeHistory.consume()
            if let target = nativeUndoTargets[step] {
                registerDocumentUndo(actionName: actionName) { manager in
                    manager.registerUndo(withTarget: target) { target in target.invoke(undo: !undo) }
                }
            }
            if changesSchema { state.schemas.reset() }
            changed()
        } catch {
            presentEngineError(error, title: undo ? "The edit couldn’t be undone." : "The edit couldn’t be redone.")
        }
    }

    /// A single view or style revision never changes imported table rows.
    /// SetStyle can also redraw a page legend. Replacement clears this proof.
    @MainActor private(set) var rowPreservingRevision: UInt64?

    func nativeHistoryDidReconcile(_ receipt: NativeHistoryReceipt) {
        // SetCrs also changes the document facet. A visibility edit on a
        // terrain layer cannot touch the open vector table either.
        let viewOnly = receipt.layers.isEmpty &&
            (receipt.document == [.view] || Set(receipt.document) == [.document, .view])
        let terrainTreeOnly = receipt.document.isEmpty && !receipt.layers.isEmpty &&
            receipt.layers.allSatisfy { edit in
                edit.facets == [.tree] && state.layers.contains { $0.id == edit.id && $0.kind == "terrain" }
            }
        let styleOnly = (receipt.document.isEmpty || receipt.document == [.page]) &&
            !receipt.layers.isEmpty && receipt.layers.allSatisfy { $0.facets == [.style] }
        rowPreservingRevision = (viewOnly || styleOnly || terrainTreeOnly) && !receipt.integrityFailure ? receipt.revision : nil
        if let layer = state.selectedFeatureLayerID,
           receipt.integrityFailure || (receipt.revision > state.featureSelectionRevision &&
            (receipt.document.contains(.data) || receipt.layers.contains(where: {
                $0.id == layer && ($0.facets.contains(.data) || $0.facets.contains(.tree))
            }))) {
            state.selectedFeatureLayerID = nil
            state.selectedFeatureIDs = []
        }
        if receipt.integrityFailure || receipt.document.contains(.data) ||
            receipt.layers.contains(where: { $0.facets.contains(.data) }) { state.sourcesChanged() }
        inspectorHistory.append(receipt, layers: state.layers)
        if receipt.document.contains(.page) { state.pagesChanged(); state.pruneSelectedArt(engine) }
        if receipt.document.contains(.tree) || receipt.layers.contains(where: { $0.facets.contains(.data) }) { state.schemas.reset() }
        switch receipt.stackChange {
        case .added:
            for step in nativeRedoSteps {
                if let target = nativeUndoTargets.removeValue(forKey: step) { undoManager?.removeAllActions(withTarget: target) }
            }
            nativeRedoSteps.removeAll()
        case .undone:
            if let step = receipt.stepId { nativeRedoSteps.insert(step) }
        case .redone:
            if let step = receipt.stepId { nativeRedoSteps.remove(step) }
        case .removedUndo, .removedRedo:
            if let step = receipt.stepId, let target = nativeUndoTargets.removeValue(forKey: step) { undoManager?.removeAllActions(withTarget: target) }
        case .unchanged: break
        }
    }

    func nativeHistoryDidReplace(_ current: DocumentLifecycleControl) {
        rowPreservingRevision = nil
        state.selectedFeatureLayerID = nil
        state.selectedFeatureIDs = []
        studioActivity.detach()
        studioActivity.attach()
        agentChat?.refreshBinding()
        proposalModel.refreshBinding()
        inspectorHistory.reset()
        state.sourcesChanged()
        let removed = nativeUndoTargets.filter { !$0.value.history.sharesHistoryWith(other: current) }
        for (step, target) in removed {
            undoManager?.removeAllActions(withTarget: target)
            nativeUndoTargets.removeValue(forKey: step)
            nativeRedoSteps.remove(step)
        }
        state.schemas.reset()
        state.pagesChanged()
        state.pruneSelectedArt(engine)
        refreshAfterNativeHistory()
    }

    func nativeHistoryIntegrityFailed(_ receipt: NativeHistoryReceipt) {
        // A failed traversal removes its exact native target; older valid Undo
        // steps stay intact. Core also clears Redo on an integrity failure.
        for step in nativeRedoSteps {
            if let target = nativeUndoTargets.removeValue(forKey: step) { undoManager?.removeAllActions(withTarget: target) }
        }
        nativeRedoSteps.removeAll()
        state.schemas.reset()
    }

    func refreshAfterNativeHistory() {
        nativeRefreshGeneration &+= 1
        guard nativeRefreshTask == nil else { return }
        nativeRefreshTask = Task { [weak self] in
            guard let self else { return }
            defer { self.nativeRefreshTask = nil }
            repeat {
                let generation = self.nativeRefreshGeneration
                let engine = self.engine
                let current = engine.documentLifecycleControl()
                let size = self.state.canvasSize
                let snapshot = await Task.detached(priority: .userInitiated) {
                    DocumentStateSnapshot.capture(engine: engine, size: size)
                }.value
                guard !current.isClosed(), current.incarnationId() == engine.documentLifecycleControl().incarnationId() else { return }
                // An asynchronous history snapshot may finish on another
                // display or after a divider drag. Its scale and hidden-layer
                // set belong to the original logical canvas dimensions.
                if size != self.state.canvasSize { continue }
                if let snapshot {
                    self.inspectorHistory.resolve(revision: UInt64(clamping: snapshot.revision), layers: snapshot.layers)
                    self.state.apply(snapshot)
                }
                if self.nativeRefreshGeneration == generation { return }
            } while !Task.isCancelled
        }
    }

    /// Call after any engine mutation.
    func changed() {
        let revision = engine.revision()
        state.refresh(from: engine)
        if UInt64(clamping: state.revision) == revision {
            inspectorHistory.resolve(revision: revision, layers: state.layers)
        }
    }

    /// Run one engine edit from the UI: `edit` returns whether it changed the
    /// project (the engine's `false` means no undo step was recorded). A
    /// change is mirrored into the undo manager as `actionName` and the UI
    /// refreshed; an engine error (e.g. “layer “Rivers” is locked”) is shown
    /// as a sheet. Calculator sheets can keep the error inline with `onError`.
    /// Schema edits invalidate SQL completion on apply, undo and redo.
    /// Returns whether the project changed.
    @discardableResult
    func performEngineEdit(_ actionName: String, changesSchema: Bool = false,
                           onError: ((Error) -> Void)? = nil, _ edit: (Engine) throws -> Bool) -> Bool {
        performScopedEngineEdit(actionName, changesSchema: changesSchema, onError: onError) { engine, _ in
            try edit(engine)
        }
    }

    @discardableResult
    func performScopedEngineEdit(_ actionName: String, changesSchema: Bool = false,
                                 expectedHistory: DocumentLifecycleControl? = nil, onError: ((Error) -> Void)? = nil,
                                 _ edit: (Engine, NativeEditAdmission) throws -> Bool) -> Bool {
        do {
            let admission = try beginNativeEngineEdit(expectedHistory: expectedHistory)
            defer { admission.finish() }
            try engine.setTerrainWritable(writable: !isLocked)
            guard try edit(engine, admission) else { return false }
            registerEngineUndo(actionName: actionName, changesSchema: changesSchema)
            if changesSchema { state.schemas.reset() }
            changed()
            return true
        } catch {
            if let onError { onError(error) }
            else { presentEngineError(error, title: "“\(actionName)” couldn’t be done.") }
            return false
        }
    }

    /// This Mac's conversation-history directory (#324); history is keyed by the
    /// document id, never stored in the package.
    var conversationService: ConversationService { .app }

    /// This document session's handle on its history: the store is opened and
    /// reconciled once per document id (again only after a Save As adopts a new id),
    /// however often the sheet opens. #329's runner uses the same handle, and must
    /// ask it for the store before reading approvals or run states (reconciliation
    /// happens on that first call). `read(from:)` records the revision the map was
    /// opened at, which reconciliation compares effects with.
    nonisolated let conversationSession: DocumentConversationSession

    /// Map › Conversation History…: the map's local conversation records, with
    /// delete, export, diagnostics, retention and import-from-original (#324).
    /// The document id is read at each use: it changes when a Save As is adopted.
    @IBAction func manageConversationHistory(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let controller = ConversationHistoryController(session: conversationSession, engine: engine) { [weak self] in
            self?.fileURL?.path
        }
        controller.document = self
        let model = ConversationHistoryModel(backend: controller)
        controller.model = model
        let sheet = NSHostingController(rootView: ConversationHistorySheet(model: model, controller: controller))
        sheet.sizingOptions = .preferredContentSize
        controller.host = sheet
        presenter.presentAsSheet(sheet)
    }

    // MARK: - Export

    /// File › Export…: the export sheet on the document window, for the
    /// current view.
    @IBAction func exportMap(_ sender: Any?) {
        do { try flushPendingDocumentEdits() }
        catch { presentError(error); return }
        guard let presenter = windowForSheet?.contentViewController else { return }
        let runner = ExportRunner(
            engine: engine,
            documentName: exportName,
            directory: fileURL?.deletingLastPathComponent(),
            canvasSize: state.canvasSize,
            preflight: { [weak self] in
                guard let self, !self.windowControllers.isEmpty else {
                    throw EngineError.Failed(message: "The document was closed before export capture.")
                }
                try self.flushPendingDocumentEdits()
            })
        runner.formHeight = min(520, max(210, (windowForSheet?.contentLayoutRect.height ?? 640) - 190))
        let sheet = NSHostingController(rootView: ExportSheet(runner: runner))
        sheet.sizingOptions = .preferredContentSize
        runner.host = sheet
        presenter.presentAsSheet(sheet)
    }

    /// The document's name without the package extension, for exported files.
    private var exportName: String {
        let name = displayName ?? "Map"
        return name.hasSuffix(".bcarto") ? String(name.dropLast(".bcarto".count)) : name
    }

    /// Edit › Copy as SVG: the current view at the canvas size, as SVG data
    /// and as plain text, so it pastes into drawing apps and text editors.
    /// Both start at `<svg`, without the file's XML declaration.
    @IBAction func copyAsSVG(_ sender: Any?) {
        guard copySVGTask == nil else { return }
        let size = state.canvasSize
        let width = UInt32(max(1, size.width.rounded()))
        let height = UInt32(max(1, size.height.rounded()))
        let options = SvgOptions(
            precision: 2, unit: .px, illustrator: false, linkPrefix: nil, outlineText: false, extent: nil)
        copySVGTask = Task { [weak self, engine] in
            defer { self?.copySVGTask = nil }
            do {
                let rendered = try await Task.detached(priority: .userInitiated) {
                    try engine.renderSvg(width: width, height: height, options: options).svg
                }.value
                guard !Task.isCancelled, self != nil else { return }
                let svg = ExportOptions.pasteboardSvg(rendered)
                let pasteboard = NSPasteboard.general
                pasteboard.clearContents()
                pasteboard.setData(Data(svg.utf8), forType: NSPasteboard.PasteboardType(UTType.svg.identifier))
                pasteboard.setString(svg, forType: .string)
            } catch {
                guard !Task.isCancelled else { return }
                self?.presentEngineError(error, title: "The map couldn’t be copied as SVG.")
            }
        }
    }

    // MARK: - Projection

    /// Map › Projection. Presets carry their CRS in `representedObject`;
    /// “Custom…” carries none and opens the picker on its Custom tab.
    @IBAction func setProjection(_ sender: Any?) {
        if let crs = (sender as? NSMenuItem)?.representedObject as? String {
            applyProjection(crs)
        } else {
            showProjectionPicker(tab: .custom)
        }
    }

    /// Whether a window of this document shows the Layout workspace, where
    /// ⇧⌘P is File › Place… (#874) and Projection… is disabled.
    var isLayoutShown: Bool {
        windowControllers.contains { ($0 as? MapWindowController)?.isLayoutVisible == true }
    }

    /// Map › Projection… (⇧⌘P): the projection picker, on its Browse tab.
    @IBAction func chooseProjection(_ sender: Any?) {
        showProjectionPicker(tab: .browse)
    }

    /// The engine validates the CRS and zooms to the data in one undo step.
    /// It returns `false`, with no undo step, when the map is already in that
    /// CRS (however it is spelled); on error nothing has changed and the
    /// message is shown as a sheet.
    @discardableResult
    func applyProjection(_ crs: String, history: DocumentLifecycleControl? = nil, revision: UInt64? = nil) -> Bool {
        performScopedEngineEdit("Change Projection", expectedHistory: history) { engine, _ in
            guard !self.isLocked else {
                throw EngineError.Failed(message: "Unlock this document before changing its projection.")
            }
            if let history, history.incarnationId() != engine.documentLifecycleControl().incarnationId() {
                throw EngineError.Failed(message: "The map was replaced. Reopen Projection.")
            }
            if let revision, revision != engine.revision() {
                throw EngineError.Failed(message: "The map changed. Reopen Projection and review the new extent.")
            }
            return try engine.setCrs(crs: crs)
        }
    }

    private func showProjectionPicker(tab: ProjectionPickerModel.Tab) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let history = engine.documentLifecycleControl()
        let revision = engine.revision()
        let model = ProjectionPickerModel(
            engine: engine, currentCrs: state.crs, viewExtent: state.extent, tab: tab, state: state
        ) { [weak self] crs in
            self?.applyProjection(crs, history: history, revision: revision)
        }
        model.locked = isLocked
        let sheet = NSHostingController(rootView: ProjectionPicker(model: model, document: self))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }

    /// Present an engine error as a sheet on the document window, with the
    /// engine's message as the explanation.
    private func presentEngineError(_ error: Error, title: String) {
        let message = if case let EngineError.Failed(text) = error { text } else { error.localizedDescription }
        let presentable = NSError(domain: "com.bettercartography.engine", code: 1, userInfo: [
            NSLocalizedDescriptionKey: title,
            NSLocalizedRecoverySuggestionErrorKey: message,
        ])
        if let window = windowForSheet {
            presentError(presentable, modalFor: window, delegate: nil, didPresent: nil, contextInfo: nil)
        } else {
            presentError(presentable)
        }
    }

    /// Ticks the active projection in Map › Projection (“Custom…” when no
    /// preset matches); enables Export… and Copy as SVG only with layers to
    /// draw.
    override func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        // Map-only commands can reach the document directly, bypassing
        // window validation. Never apply them to a parked map from Scenes.
        if (windowForSheet?.windowController as? MapWindowController)?.isSceneVisible == true,
           let action = menuItem.action,
           [#selector(chooseProjection(_:)), #selector(setProjection(_:)),
            #selector(copyAsSVG(_:)), #selector(exportMap(_:)), #selector(exportGPX(_:)),
            #selector(exportGeographicData(_:)), #selector(showMeasurementInspector(_:)),
            #selector(showThematicInspector(_:)), #selector(showScaleRepresentations(_:)),
            #selector(showVisibilitySettings(_:)), #selector(generateContours(_:)),
            #selector(generateTerrainClasses(_:))].contains(action) {
            return false
        }
        if menuItem.action == #selector(copyAsSVG(_:)) {
            return !state.layers.isEmpty && copySVGTask == nil
        }
        if menuItem.action == #selector(showGeographicFeatures(_:)) {
            guard let owner = windowForSheet?.windowController as? MapWindowController else { return false }
            return owner.hasMapCommandTarget && !proposalModel.hasComparison && state.selectedLayerIDs.count == 1 &&
                state.layers.contains { $0.id == state.selectedLayerID && $0.kind == "vector" }
        }
        if menuItem.action == #selector(exportGeographicData(_:)) {
            let selection = state.layers.filter { state.selectedLayerIDs.contains($0.id) }
            return (1...16).contains(selection.count) && selection.allSatisfy { $0.kind == "vector" }
        }
        if menuItem.action == #selector(exportGPX(_:)) {
            return state.layers.contains { $0.id == state.selectedLayerID && $0.kind == "vector" }
        }
        if menuItem.action == #selector(exportMap(_:)) {
            return !state.layers.isEmpty
        }
        // #874: ⇧⌘P is File › Place… while the Layout workspace is shown.
        if menuItem.action == #selector(chooseProjection(_:)) {
            return !isLayoutShown
        }
        guard menuItem.action == #selector(setProjection(_:)) else {
            return super.validateMenuItem(menuItem)
        }
        let current = state.crs
        if let crs = menuItem.representedObject as? String {
            menuItem.state = crs == current ? .on : .off
        } else {
            let isPreset = menuItem.menu?.items.contains { ($0.representedObject as? String) == current } ?? false
            menuItem.state = isPreset ? .off : .on
        }
        return true
    }

    static func requiresImportReview(_ url: URL) -> Bool {
        StudioLocalInput.reviewFormats.contains(url.pathExtension.lowercased())
    }

    static let importableTypes: [UTType] = [
        .json, .commaSeparatedText,
        UTType(filenameExtension: "geojson"), UTType(filenameExtension: "gpkg"),
        UTType(filenameExtension: "shp"), UTType(filenameExtension: "parquet"),
        UTType(filenameExtension: "geoparquet"),
        UTType(filenameExtension: "fgb"), UTType(filenameExtension: "kml"), UTType(filenameExtension: "kmz"),
        UTType(filenameExtension: "gpx"), UTType(filenameExtension: "gml"),
    ].compactMap { $0 } + RasterOptions.rasterExtensions.compactMap { UTType(filenameExtension: $0) }
}
