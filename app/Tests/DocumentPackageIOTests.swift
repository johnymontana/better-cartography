// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import ObjectiveC
import Testing

@MainActor
@Suite(.serialized)
struct DocumentPackageIOTests {
    private let type = "com.bettercartography.bcarto.project"

    @Test func appKitFirstSaveSaveAsAndReopenUseURLContentsAndPreserveOriginal() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: first, operation: .saveOperation)
        #expect(document.fileURL == first)
        #expect(!document.isDocumentEdited)
        let original = try Data(contentsOf: first.appendingPathComponent("project.json"))
        // Large unrelated content is file-backed carry-forward, never a wrapper
        // loaded in one Data. Managed terrain byte integrity has engine tests.
        let carried = first.appendingPathComponent("cache/stream.bin")
        FileManager.default.createFile(atPath: carried.path, contents: nil)
        let file = try FileHandle(forWritingTo: carried)
        let chunk = Data(repeating: 37, count: 64 * 1024)
        for _ in 0..<1024 { try file.write(contentsOf: chunk) }
        try file.close()
        document.engine.newProject(name: "Save As copy")
        document.updateChangeCount(.changeDone)
        try await save(document, to: copy, operation: .saveAsOperation)
        #expect(document.fileURL == copy)
        #expect(!document.isDocumentEdited)
        #expect(try Data(contentsOf: first.appendingPathComponent("project.json")) == original)
        let size = try FileManager.default.attributesOfItem(atPath: copy.appendingPathComponent("cache/stream.bin").path)[.size] as? NSNumber
        #expect(size?.uint64Value == 64 * 1024 * 1024)
        let reopened = PackageProbeDocument()
        defer { reopened.close() }
        try reopened.read(from: copy, ofType: type)
        #expect(try reopened.engine.projectJson() == document.engine.projectJson())
        #expect(document.probe.writeCount == 2)
        #expect(document.probe.usedBackgroundWriter)
    }

    @Test func inheritedURLInitializerConstructsAndReadsOffMainThread() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("background-open.bcarto")
        let engine = Engine()
        engine.newProject(name: "Opened on AppKit's background queue")
        try DocumentPackageIO.write(contents: engine.preparePackageWrite(), to: package, original: nil)
        let type = type
        let document = try await Task.detached {
            try openPackageProbeThroughObjectiveC(package, type: type)
        }.value
        defer { document.close() }
        #expect(PackageProbeDocument.canConcurrentlyReadDocuments(ofType: type))
        #expect(document.probe.usedBackgroundReader)
        #expect(document.fileURL == package)
        #expect(document.fileType == type)
        #expect(try document.engine.projectJson().contains("Opened on AppKit's background queue"))
    }

    @Test func appKitAbandonsFailedCandidateWithoutReplacingSavedPackage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("atomic.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        document.engine.newProject(name: "Must not replace saved map")
        document.updateChangeCount(.changeDone)
        document.probe.failAfterWriting = true
        do {
            try await save(document, to: package, operation: .saveOperation)
            Issue.record("Injected candidate failure must be reported")
        } catch { }
        #expect(document.isDocumentEdited)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        let reopened = PackageProbeDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        #expect(try reopened.engine.projectJson().contains("Package probe"))
    }

    @Test func autosaveFlushesAnOtherwiseCleanDraftBeforeTestingDirtyState() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("autosave.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            document.engine.newProject(name: "Pending autosave draft")
            document.updateChangeCount(.changeDone)
        }
        // A transient gesture/text field has not registered an Undo entry yet.
        // NSDocument's default autosave checks this before calling save(to:).
        #expect(!document.hasUnautosavedChanges)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.autosave(withImplicitCancellability: false) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
        #expect(commits == 1)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Pending autosave draft"))
        document.pendingEdits.flush()
        #expect(commits == 1)
    }

    @Test func closeApprovalFlushesACleanDraftBeforeAppKitDecidesWhetherToAutosave() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("close-approval.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            document.engine.newProject(name: "Draft saved before close approval")
            document.updateChangeCount(.changeDone)
        }
        #expect(!document.hasUnautosavedChanges)
        let delegate = CloseApprovalProbe()
        let shouldClose = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
            delegate.completion = { continuation.resume(returning: $0) }
            document.canClose(withDelegate: delegate,
                              shouldClose: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                              contextInfo: nil)
        }
        #expect(shouldClose)
        #expect(delegate.callbacks == 1)
        #expect(commits == 1)
        #expect(document.probe.writeCount == 2)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Draft saved before close approval"))
        document.pendingEdits.flush()
        #expect(commits == 1)

        // An explicit close after a discard decision must still cancel drafts;
        // the save preflight belongs to canClose, not close itself.
        draft.set(in: document.pendingEdits, phase: .text) { commits += 1 }
        document.close()
        document.pendingEdits.flush()
        #expect(commits == 1)
    }

    @Test func duplicateFlushesBeforeItsDirectSafeWriteWithoutDocumentControllerRegistration() throws {
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .style) {
            commits += 1
            document.engine.newProject(name: "Pending duplicate draft")
            document.updateChangeCount(.changeDone)
        }
        document.probe.failAfterWriting = true
        do {
            _ = try document.duplicate()
            Issue.record("Duplicate must reach the sentinel write failure")
        } catch {
            // Stop after testing AppKit's actual Duplicate→safe-write dispatch,
            // before its document-controller registration (unavailable hostless).
            document.willNotPresentError(error)
        }
        #expect(commits == 1)
        #expect(document.probe.writeCount == 1)
        #expect(document.probe.lastProject?.contains("Pending duplicate draft") == true)
        #expect(document.saveCallbacks == 0, "Duplicate bypasses save(to:); it needs its own flush")
        #expect(document.isDocumentEdited)
    }

    @Test func revertDiscardsDraftCallbacksBeforeReadAndTheyCannotReturnOnNextSave() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("revert.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let original = try document.engine.projectJson()
        document.engine.newProject(name: "Unwanted committed changes")
        document.updateChangeCount(.changeDone)
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            document.engine.newProject(name: "Stale draft must not return")
            document.updateChangeCount(.changeDone)
        }
        try document.revert(toContentsOf: package, ofType: type)
        #expect(try document.engine.projectJson() == original)
        #expect(!document.isDocumentEdited)
        try await save(document, to: package, operation: .saveOperation)
        #expect(commits == 0)
        #expect(try document.engine.projectJson() == original)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8) == original)
    }

    private func save(_ document: NSDocument, to url: URL,
                      operation: NSDocument.SaveOperationType) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: url, ofType: type, for: operation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
    }
}

@MainActor
private final class CloseApprovalProbe: NSObject {
    var completion: ((Bool) -> Void)?
    private(set) var callbacks = 0

    @objc func document(_ document: NSDocument, shouldClose: Bool,
                        contextInfo: UnsafeMutableRawPointer?) {
        callbacks += 1
        let completion = completion
        self.completion = nil
        completion?(shouldClose)
    }
}

private final class PackageWriteProbe: @unchecked Sendable {
    private let lock = NSLock()
    private var fail = false
    private var count = 0
    private var background = false
    private var backgroundRead = false
    private var project: String?
    var failAfterWriting: Bool {
        get { lock.withLock { fail } }
        set { lock.withLock { fail = newValue } }
    }
    var writeCount: Int { lock.withLock { count } }
    var usedBackgroundWriter: Bool { lock.withLock { background } }
    var usedBackgroundReader: Bool { lock.withLock { backgroundRead } }
    func didRead() { lock.withLock { backgroundRead = !Thread.isMainThread } }
    var lastProject: String? { lock.withLock { project } }
    func didWrite(to url: URL) throws {
        let json = try String(contentsOf: url.appendingPathComponent("project.json"), encoding: .utf8)
        let shouldFail = lock.withLock {
            count += 1; background = background || !Thread.isMainThread; project = json
            return fail
        }
        if shouldFail { throw CocoaError(.fileWriteUnknown) }
    }
}

private final class PackageProbeDocument: NSDocument {
    let engine = Engine()
    let probe = PackageWriteProbe()
    @MainActor lazy var pendingEdits = PendingDocumentEdits()
    private(set) var saveCallbacks = 0
    override class var autosavesInPlace: Bool { true }
    override func save(to url: URL, ofType typeName: String,
                       for saveOperation: NSDocument.SaveOperationType,
                       completionHandler: @escaping (Error?) -> Void) {
        saveCallbacks += 1
        pendingEdits.flush()
        super.save(to: url, ofType: typeName, for: saveOperation, completionHandler: completionHandler)
    }
    override func autosave(withImplicitCancellability cancellable: Bool,
                           completionHandler: @escaping (Error?) -> Void) {
        pendingEdits.flush()
        super.autosave(withImplicitCancellability: cancellable, completionHandler: completionHandler)
    }
    override func duplicate() throws -> NSDocument {
        pendingEdits.flush()
        return try super.duplicate()
    }
    override func revert(toContentsOf url: URL, ofType typeName: String) throws {
        pendingEdits.cancelAll()
        try super.revert(toContentsOf: url, ofType: typeName)
    }
    override func canClose(withDelegate delegate: Any, shouldClose shouldCloseSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        pendingEdits.flush()
        super.canClose(withDelegate: delegate, shouldClose: shouldCloseSelector, contextInfo: contextInfo)
    }
    override func close() { pendingEdits.cancelAll(); super.close() }
    nonisolated override init() { super.init(); engine.newProject(name: "Package probe") }
    nonisolated override class func canConcurrentlyReadDocuments(ofType typeName: String) -> Bool {
        typeName == "com.bettercartography.bcarto.project"
    }
    nonisolated override func read(from url: URL, ofType typeName: String) throws {
        try DocumentPackageIO.read(engine: engine, from: url)
        probe.didRead()
    }
    nonisolated override func write(to url: URL, ofType typeName: String,
                                    for saveOperation: NSDocument.SaveOperationType,
                                    originalContentsURL original: URL?) throws {
        let contents = try engine.preparePackageWrite()
        unblockUserInteraction()
        try DocumentPackageIO.write(contents: contents, to: url, original: original)
        try probe.didWrite(to: url)
    }
    override func canAsynchronouslyWrite(to url: URL, ofType typeName: String,
                                         for saveOperation: NSDocument.SaveOperationType) -> Bool { true }
}

/// Reproduce NSDocumentController's Objective-C opening dispatch. Calling a
/// Swift convenience initializer with `await` would hop to MainActor and hide
/// the exact inherited-init actor assertion this regression guards against.
nonisolated private func openPackageProbeThroughObjectiveC(_ url: URL, type: String) throws -> PackageProbeDocument {
    #expect(!Thread.isMainThread)
    typealias Allocate = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>
    typealias Initialize = @convention(c) (AnyObject, Selector, NSURL, NSString,
        AutoreleasingUnsafeMutablePointer<NSError?>?) -> Unmanaged<AnyObject>?
    let allocateSelector = NSSelectorFromString("alloc")
    let initializeSelector = NSSelectorFromString("initWithContentsOfURL:ofType:error:")
    guard let allocateMethod = class_getClassMethod(PackageProbeDocument.self, allocateSelector),
          let initializeMethod = class_getInstanceMethod(PackageProbeDocument.self, initializeSelector) else {
        throw CocoaError(.fileReadUnknown)
    }
    let allocate = unsafeBitCast(method_getImplementation(allocateMethod), to: Allocate.self)
    let initialize = unsafeBitCast(method_getImplementation(initializeMethod), to: Initialize.self)
    let allocated = allocate(PackageProbeDocument.self, allocateSelector)
    var error: NSError?
    // Objective-C init consumes the alloc ownership, including its failure path.
    guard let initialized = initialize(allocated.takeUnretainedValue(), initializeSelector,
                                       url as NSURL, type as NSString, &error) else {
        throw error ?? CocoaError(.fileReadUnknown) as NSError
    }
    guard let document = initialized.takeRetainedValue() as? PackageProbeDocument else {
        throw CocoaError(.fileReadUnknown)
    }
    return document
}
