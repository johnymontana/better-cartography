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
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            document.engine.newProject(name: "Pending autosave draft and terrain")
            document.updateChangeCount(.changeDone)
        }, discard: {})
        #expect(document.hasUnautosavedChanges)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.autosave(withImplicitCancellability: false) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
        #expect(commits == 1)
        #expect(terrainCommits == 1)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Pending autosave draft"))
        try document.flushPendingDocumentEdits()
        #expect(commits == 1)
        #expect(terrainCommits == 1)
    }

    @Test(arguments: [false, true])
    func terrainUndoRegistrationIsVisibleToImmediateWrite(closeApproval: Bool) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("undo-registration.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let undo = try #require(document.undoManager)
        #expect(undo.groupingLevel == 0)
        let draft = PendingTerrainEdit()
        var commits = 0
        draft.set(in: document.terrainEdits, validate: {}, commit: {
            commits += 1
            // Use the production registration boundary, with no explicit
            // change-count call and no test-owned group hiding its timing.
            document.setUndoableProjectName("Terrain registered with Undo")
        }, discard: {})
        if closeApproval {
            let delegate = CloseApprovalProbe()
            let shouldClose = await withCheckedContinuation { continuation in
                delegate.completion = { continuation.resume(returning: $0) }
                document.canClose(withDelegate: delegate,
                                  shouldClose: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                                  contextInfo: nil)
            }
            #expect(shouldClose)
            #expect(delegate.callbacks == 1)
        } else {
            try await autosave(document)
        }
        #expect(commits == 1)
        #expect(document.probe.writeCount == 2)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Terrain registered with Undo"))
        #expect(!document.hasUnautosavedChanges)
        #expect(!document.isDocumentEdited)
        #expect(undo.groupingLevel == 0)
        #expect(undo.groupsByEvent)

        undo.undo()
        #expect(try document.engine.projectJson().contains("Package probe"))
        #expect(document.hasUnautosavedChanges)
        try await autosave(document)
        #expect(!document.hasUnautosavedChanges)
        undo.redo()
        #expect(try document.engine.projectJson().contains("Terrain registered with Undo"))
        #expect(document.hasUnautosavedChanges)
        try await autosave(document)
        #expect(!document.hasUnautosavedChanges)
        #expect(!document.isDocumentEdited)
        #expect(document.probe.writeCount == 4)

        // Two accepted gestures in the same event must stay two Undo steps.
        document.setUndoableProjectName("First gesture")
        document.setUndoableProjectName("Second gesture")
        undo.undo()
        #expect(try document.engine.projectJson().contains("First gesture"))
        undo.undo()
        #expect(try document.engine.projectJson().contains("Terrain registered with Undo"))
        #expect(!document.isDocumentEdited)
    }

    @Test(arguments: ["terrain", "legacy"])
    func queuedAutosaveRejectsInterveningEditsAndCanBeRetried(kind: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("queued-save.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let first = PendingTerrainEdit()
        first.set(in: document.terrainEdits, validate: {}, commit: {
            document.setUndoableProjectName("First accepted draft")
        }, discard: {})
        try document.flushPendingDocumentEdits()
        // Establish the gate only after command acceptance: AppKit itself
        // synchronously waits when a new Undo group closes during an activity.
        var releaseActivity: (() -> Void)?
        await withCheckedContinuation { continuation in
            document.performActivity(withSynchronousWaiting: false) {
                releaseActivity = $0
                continuation.resume()
            }
        }
        let release = try #require(releaseActivity)
        let laterTerrain = PendingTerrainEdit()
        let laterLegacy = PendingDocumentEdit()
        var callbacks = 0
        let failure: Error? = await withCheckedContinuation { continuation in
            document.autosave(withImplicitCancellability: false) { error in
                callbacks += 1
                continuation.resume(returning: error)
            }
            // The acceptance barrier is queued behind the held activity.
            // Mutate before releasing it, without timing sleeps or polling.
            switch kind {
            case "terrain":
                laterTerrain.set(in: document.terrainEdits, validate: {}, commit: {
                    document.setUndoableProjectName("Later edit")
                }, discard: {})
            default:
                laterLegacy.set(in: document.pendingEdits, phase: .text) {
                    document.setUndoableProjectName("Later edit")
                }
            }
            release()
        }
        #expect(failure as? PendingTerrainEditError == .changedDuringFlush)
        #expect(callbacks == 1)
        #expect(document.probe.writeCount == 1)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        #expect(!first.isPending)
        if kind == "terrain" { #expect(laterTerrain.isPending) }
        if kind == "legacy" { #expect(document.pendingEdits.hasPendingEdits) }
        try await autosave(document)
        #expect(document.probe.writeCount == 2)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Later edit"))
    }

    @Test(arguments: ["clean", "accepted", "pending"])
    func timerStyleAutosaveDoesNotQueueBehindItsAppKitActivity(state: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("timer-save.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let draft = PendingTerrainEdit()
        if state == "accepted" {
            document.setUndoableProjectName("Timer accepted edit")
        } else if state == "pending" {
            draft.set(in: document.terrainEdits, validate: {}, commit: {
                document.setUndoableProjectName("Timer pending edit")
            }, discard: {})
        }
        let delegate = CloseApprovalProbe()
        var result: Bool?
        delegate.completion = { result = $0 }
        let context = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
        defer { context.deallocate() }
        document.autosave(withDelegate: delegate,
                          didAutosave: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                          contextInfo: context)
        let deadline = ContinuousClock.now + .seconds(3)
        while result == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(result != nil, "AppKit's timer delegate entry must finish even on a clean map")
        #expect(result == true)
        #expect(delegate.callbacks == 1)
        #expect(delegate.lastDocument === document)
        #expect(delegate.lastContext == context)
        #expect(!document.hasUnautosavedChanges)
        #expect(!draft.isPending)
        if state != "clean" {
            #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
                .contains("Timer \(state) edit"))
        }
        try await autosave(document)
        #expect(document.probe.writeCount == (state == "clean" ? 1 : 2))
    }

    @Test func repeatedSaveActionsReleaseTheirDocumentActivity() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("save-action.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        for name in ["First accepted Save", "Second accepted Save"] {
            let draft = PendingTerrainEdit()
            var valid = false
            draft.set(in: document.terrainEdits, validate: {
                if !valid { throw CocoaError(.validationMissingMandatoryProperty) }
            }, commit: {
                document.setUndoableProjectName(name)
            }, discard: {})
            let previousErrors = document.presentedErrors
            document.save(nil)
            #expect(document.presentedErrors == previousErrors + 1)
            #expect(draft.isPending)
            valid = true
            document.save(nil)
            var activityReleased = false
            document.performActivity(withSynchronousWaiting: false) { done in
                done()
                activityReleased = true
            }
            // save(_:) has no public completion. Check its real AppKit queue
            // with a bounded deadline so a retained activity fails, not hangs.
            let deadline = ContinuousClock.now + .seconds(3)
            while !activityReleased && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            try #require(activityReleased, "Save action must release its activity after the delegate callback")
            #expect(document.presentedErrors == previousErrors + 1)
            #expect(!document.isDocumentEdited)
            #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
                .contains(name))
            document.undoManager?.undo()
            #expect(document.isDocumentEdited)
            document.save(nil)
            activityReleased = false
            document.performActivity(withSynchronousWaiting: false) { done in
                done()
                activityReleased = true
            }
            let undoDeadline = ContinuousClock.now + .seconds(3)
            while !activityReleased && ContinuousClock.now < undoDeadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            try #require(activityReleased, "Save following Undo must also release its activity")
            #expect(!document.isDocumentEdited)
            #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
                .contains("Package probe"))
        }
        #expect(document.probe.writeCount == 5)
    }

    @Test func commandRegistrationPreservesCallerOwnedUndoGroup() async throws {
        let document = PackageProbeDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        document.setUndoableProjectName("First grouped command")
        document.setUndoableProjectName("Second grouped command")
        #expect(undo.groupingLevel == 1)
        #expect(!undo.groupsByEvent)
        undo.endUndoGrouping()
        await withCheckedContinuation { continuation in
            document.performActivity(withSynchronousWaiting: false) { finish in
                finish()
                continuation.resume()
            }
        }
        #expect(document.isDocumentEdited)
        undo.undo()
        #expect(try document.engine.projectJson().contains("Package probe"))
        #expect(!document.isDocumentEdited)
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
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            document.engine.newProject(name: "Draft saved before close approval including terrain")
            document.updateChangeCount(.changeDone)
        }, discard: {})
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
        #expect(terrainCommits == 1)
        #expect(document.probe.writeCount == 2)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Draft saved before close approval"))
        try document.flushPendingDocumentEdits()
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
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            document.engine.newProject(name: "Pending duplicate draft and terrain")
            document.updateChangeCount(.changeDone)
        }, discard: {})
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
        #expect(terrainCommits == 1)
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

    @Test(arguments: ["Save", "Save As", "save callback", "Save As callback", "autosave", "timer autosave", "Duplicate", "close", "Quit review"])
    func invalidTerrainDraftVetoesDocumentOperationsAndCanBeCorrected(route: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("draft.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let original = try document.engine.projectJson()
        let originalFile = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let draft = PendingTerrainEdit()
        let text = PendingDocumentEdit()
        let style = PendingDocumentEdit()
        let validation = TerrainDraftValidationProbe()
        var events: [String] = []
        draft.set(in: document.terrainEdits, validate: {
            if !validation.valid { throw CocoaError(.validationMissingMandatoryProperty) }
        }, commit: {
            events.append("terrain")
            document.engine.newProject(name: "Corrected terrain draft")
            document.updateChangeCount(.changeDone)
        }, discard: { events.append("discard") })
        text.set(in: document.pendingEdits, phase: .text) {
            events.append("text")
            style.set(in: document.pendingEdits, phase: .style) { events.append("style") }
        }
        var completionCount = 0
        switch route {
        case "Save": document.save(nil)
        case "Save As": document.saveAs(nil)
        case "Duplicate":
            #expect(throws: CocoaError.self) { _ = try document.duplicate() }
        case "timer autosave":
            let delegate = CloseApprovalProbe()
            let saved = await withCheckedContinuation { continuation in
                delegate.completion = { continuation.resume(returning: $0) }
                document.autosave(withDelegate: delegate,
                                  didAutosave: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                                  contextInfo: nil)
            }
            #expect(!saved)
            #expect(delegate.callbacks == 1)
        case "Quit review":
            let controller = NSDocumentController.shared
            controller.addDocument(document)
            #expect(controller.hasEditedDocuments, "Quit must discover otherwise-clean terrain drafts")
            let delegate = ControllerCloseApprovalProbe()
            let shouldClose = await withCheckedContinuation { continuation in
                delegate.completion = { continuation.resume(returning: $0) }
                controller.closeAllDocuments(withDelegate: delegate,
                                             didCloseAllSelector: #selector(ControllerCloseApprovalProbe.controller(_:didCloseAll:contextInfo:)),
                                             contextInfo: nil)
            }
            #expect(!shouldClose)
            #expect(delegate.callbacks == 1)
            #expect(controller.documents.contains { $0 === document })
        case "close":
            let delegate = CloseApprovalProbe()
            let context = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
            defer { context.deallocate() }
            let shouldClose = await withCheckedContinuation { continuation in
                delegate.completion = { continuation.resume(returning: $0) }
                document.canClose(withDelegate: delegate,
                                  shouldClose: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                                  contextInfo: context)
            }
            #expect(!shouldClose)
            #expect(delegate.callbacks == 1)
            #expect(delegate.lastDocument === document)
            #expect(delegate.lastContext == context)
        default:
            let error = await withCheckedContinuation { (continuation: CheckedContinuation<Error?, Never>) in
                let complete: (Error?) -> Void = { error in
                    completionCount += 1
                    continuation.resume(returning: error)
                }
                if route == "autosave" {
                    document.autosave(withImplicitCancellability: true, completionHandler: complete)
                } else {
                    document.save(to: route == "Save As callback" ? copy : package, ofType: type,
                                  for: route == "Save As callback" ? .saveAsOperation : .saveOperation,
                                  completionHandler: complete)
                }
            }
            #expect(error != nil)
            #expect(completionCount == 1)
        }
        #expect(events.isEmpty)
        #expect(document.probe.writeCount == 1, "Invalid draft never reaches the writer")
        #expect(document.isDocumentEdited, "Quit must review the draft even though durable history is unchanged")
        #expect(draft.isPending)
        #expect(try document.engine.projectJson() == original)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == originalFile)
        #expect(!FileManager.default.fileExists(atPath: copy.path))
        #expect(document.presentedErrors == (["Save", "Save As", "timer autosave", "close", "Quit review"].contains(route) ? 1 : 0))

        validation.valid = true
        try await save(document, to: copy, operation: .saveAsOperation)
        #expect(events == ["text", "style", "terrain"])
        #expect(document.probe.writeCount == 2)
        #expect(!draft.isPending)
        #expect(try String(contentsOf: copy.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Corrected terrain draft"))
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == originalFile)
        try document.flushPendingDocumentEdits()
        #expect(events == ["text", "style", "terrain"], "Accepted gesture cannot commit a second time")
    }

    @Test func explicitDiscardAndRevertCancelTerrainWithoutAcceptingIt() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("discard.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.updateChangeCount(.changeDone)
        try await save(document, to: package, operation: .saveOperation)
        let original = try document.engine.projectJson()
        let draft = PendingTerrainEdit()
        var discarded = 0
        var committed = 0
        let register = {
            draft.set(in: document.terrainEdits, validate: { throw CocoaError(.validationMissingMandatoryProperty) },
                      commit: { committed += 1 }, discard: { discarded += 1 })
        }
        register()
        try document.revert(toContentsOf: package, ofType: type)
        try document.flushPendingDocumentEdits()
        #expect(discarded == 1)
        #expect(committed == 0)
        #expect(try document.engine.projectJson() == original)
        register()
        document.close()
        try document.flushPendingDocumentEdits()
        #expect(discarded == 2)
        #expect(committed == 0)
        #expect(document.probe.writeCount == 1)
    }

    private func autosave(_ document: PackageProbeDocument) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.autosave(withImplicitCancellability: false) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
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
private final class TerrainDraftValidationProbe { var valid = false }

@MainActor
private final class ControllerCloseApprovalProbe: NSObject {
    var completion: ((Bool) -> Void)?
    private(set) var callbacks = 0

    @objc func controller(_ controller: NSDocumentController, didCloseAll: Bool,
                          contextInfo: UnsafeMutableRawPointer?) {
        callbacks += 1
        let completion = completion
        self.completion = nil
        completion?(didCloseAll)
    }
}

@MainActor
private final class CloseApprovalProbe: NSObject {
    var completion: ((Bool) -> Void)?
    private(set) var callbacks = 0
    private(set) weak var lastDocument: NSDocument?
    private(set) var lastContext: UnsafeMutableRawPointer?

    @objc func document(_ document: NSDocument, shouldClose: Bool,
                        contextInfo: UnsafeMutableRawPointer?) {
        callbacks += 1
        lastDocument = document
        lastContext = contextInfo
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

private final class PackageProbeDocument: DraftAwareDocument {
    let engine = Engine()
    let probe = PackageWriteProbe()
    private(set) var saveCallbacks = 0
    private(set) var presentedErrors = 0
    private var undoProjectName = "Package probe"
    func setUndoableProjectName(_ name: String) {
        let previous = undoProjectName
        undoProjectName = name
        engine.newProject(name: name)
        registerDocumentUndo(actionName: "Edit terrain") { manager in
            manager.registerUndo(withTarget: self) { target in
                target.setUndoableProjectName(previous)
            }
        }
    }
    override class var autosavesInPlace: Bool { true }
    override func save(to url: URL, ofType typeName: String,
                       for saveOperation: NSDocument.SaveOperationType,
                       completionHandler: @escaping (Error?) -> Void) {
        saveCallbacks += 1
        super.save(to: url, ofType: typeName, for: saveOperation, completionHandler: completionHandler)
    }
    override func presentError(_ error: Error) -> Bool {
        presentedErrors += 1
        willNotPresentError(error)
        return false
    }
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
