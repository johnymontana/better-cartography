// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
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

private final class PackageWriteProbe: @unchecked Sendable {
    private let lock = NSLock()
    private var fail = false
    private var count = 0
    private var background = false
    private var project: String?
    var failAfterWriting: Bool {
        get { lock.withLock { fail } }
        set { lock.withLock { fail = newValue } }
    }
    var writeCount: Int { lock.withLock { count } }
    var usedBackgroundWriter: Bool { lock.withLock { background } }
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
    let pendingEdits = PendingDocumentEdits()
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
    override func close() { pendingEdits.cancelAll(); super.close() }
    override init() { super.init(); engine.newProject(name: "Package probe") }
    nonisolated override func read(from url: URL, ofType typeName: String) throws {
        try DocumentPackageIO.read(engine: engine, from: url)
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
