// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
#if os(macOS)
import AppKit
#endif

/// Exercise the host's public document surface, including its real save and
/// history callbacks. Only the host fixture knows how to pause a package write.
@MainActor @Suite(.serialized)
struct DocumentSessionContractTests {
    @Test func oneEditOneUndoAndRedo() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        let original = document.engine.crs()
        #expect(!document.isDocumentEdited)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let edited = document.performEngineEdit("Change Projection") { try $0.setCrs(crs: "EPSG:8857") }
        manager.endUndoGrouping()
        #expect(edited)
        #expect(document.state.crs == "EPSG:8857")
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges)
        #expect(manager.undoActionName == "Change Projection")
        manager.undo()
        #expect(document.engine.crs() == original)
        #expect(document.state.crs == original)
        #expect(!manager.canUndo)
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
        manager.redo()
        #expect(document.state.crs == "EPSG:8857")
        #expect(document.isDocumentEdited)
        #expect(!manager.canRedo)
    }

    @Test func lockedProjectionDoesNotRegisterAnEdit() {
        let document = LockedSessionDocument()
        defer { document.close() }
        let before = document.engine.revision()
        #expect(document.isLocked)
        #expect(!document.applyProjection("EPSG:8857"))
        #expect(document.refusals == 1)
        #expect(document.engine.revision() == before)
        #expect(!document.isDocumentEdited)
        #expect(document.undoManager?.canUndo == false)
    }

    @Test func saveCommitsPendingFieldsAndRevertDiscardsNewDrafts() async throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let document = SessionDocument(root: root)
        defer { document.close() }
        let draft = PendingDocumentEdit()
        draft.set(in: document.pendingEdits, phase: .text) {
            #expect(document.applyProjection("EPSG:8857"))
        }
        #expect(document.isDocumentEdited)
        try await document.saveFixture()
        #expect(!document.hasRegisteredDrafts)
        #expect(!document.isDocumentEdited)
        #expect(try document.savedCRS() == "EPSG:8857")

        let previous = document.engine.documentLifecycleControl()
        #expect(document.applyProjection("EPSG:4326"))
        draft.set(in: document.pendingEdits, phase: .text) { Issue.record("Revert committed an old draft") }
        try document.revertFixture()
        try document.flushPendingDocumentEdits()
        #expect(document.state.crs == "EPSG:8857")
        #expect(!document.hasRegisteredDrafts)
        #expect(!document.isDocumentEdited)
        var refused = false
        let changed = document.performScopedEngineEdit("Stale edit", expectedHistory: previous,
                                                        onError: { _ in refused = true }) { _, _ in
            Issue.record("Replaced session admitted an edit")
            return false
        }
        #expect(!changed && refused)
    }

    @Test func editDuringWriteSurvivesSaveAcknowledgement() async throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let document = PausedSessionDocument(root: root)
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        #expect(document.applyProjection("EPSG:8857"))
        manager.endUndoGrouping()
        try await document.saveWhileWriting {
            manager.beginUndoGrouping()
            #expect(document.applyProjection("EPSG:4326"))
            manager.endUndoGrouping()
        }
        #expect(try document.savedCRS() == "EPSG:8857")
        #expect(document.state.crs == "EPSG:4326")
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges)
        manager.undo()
        #expect(document.state.crs == "EPSG:8857")
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
    }

    private func temporaryDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
}

#if os(macOS)
private final class LockedSessionDocument: MapDocument {
    override var isLocked: Bool { true }
    private(set) var refusals = 0
    override func presentError(_ error: Error) -> Bool {
        refusals += 1
        willNotPresentError(error)
        return false
    }
}

private class SessionDocument: MapDocument {
    private let package: URL
    private let type = "com.bettercartography.bcarto.project"

    init(root: URL) {
        package = root.appendingPathComponent("Map.bcarto")
        super.init(identityRegistry: DocumentFileIdentityRegistry(directory: root.appendingPathComponent("Registry")))
        fileType = type
    }

    func saveFixture() async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
    }

    func savedCRS() throws -> String {
        let reopened = Engine()
        try DocumentPackageIO.read(engine: reopened, from: package)
        return reopened.crs()
    }

    func revertFixture() throws { try revert(toContentsOf: package, ofType: type) }
}

private final class PausedSessionDocument: SessionDocument {
    nonisolated private let captured = AsyncStream<Void>.makeStream()
    nonisolated private let resumeWriter = DispatchSemaphore(value: 0)

    func saveWhileWriting(_ edit: () -> Void) async throws {
        let save = Task {
            defer { captured.continuation.finish() }
            try await saveFixture()
        }
        for await _ in captured.stream {
            edit()
            resumeWriter.signal()
            break
        }
        try await save.value
    }

    nonisolated override func write(to url: URL, ofType typeName: String,
                                    for operation: NSDocument.SaveOperationType,
                                    originalContentsURL original: URL?) throws {
        try super.write(to: url, ofType: typeName, for: operation, originalContentsURL: original)
        // The immutable candidate is complete, but the save callback cannot
        // yet acknowledge its token. Only the background writer may wait.
        guard !Thread.isMainThread else { throw CocoaError(.fileWriteUnknown) }
        captured.continuation.yield()
        guard resumeWriter.wait(timeout: .now() + 30) == .success else { throw CocoaError(.fileWriteUnknown) }
    }
}
#endif
