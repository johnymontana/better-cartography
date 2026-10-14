// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import ObjectiveC
import Observation
import SwiftUI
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
        document.markDocumentNonUndoableChange()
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
        try document.engine.newProject(name: "Save As copy")
        document.markDocumentNonUndoableChange()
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
        try engine.newProject(name: "Opened on AppKit's background queue")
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

    @Test func inheritedRecoveryInitializerReadsOffMainAndPreservesRecoveryDirtySemantics() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let original = directory.appendingPathComponent("original.bcarto")
        let recovery = directory.appendingPathComponent("recovered.bcarto")
        let engine = Engine()
        try engine.newProject(name: "Original saved model")
        try DocumentPackageIO.write(contents: engine.preparePackageWrite(), to: original, original: nil)
        try engine.newProject(name: "Recovered accepted model")
        try DocumentPackageIO.write(contents: engine.preparePackageWrite(), to: recovery, original: nil)
        let type = type
        let document = try await Task.detached {
            try openRecoveredPackageProbeThroughObjectiveC(original, recovery: recovery, type: type)
        }.value
        defer { document.close() }
        #expect(document.probe.usedBackgroundReader)
        #expect(document.fileURL == original)
        #expect(try document.engine.projectJson().contains("Recovered accepted model"))
        #expect(document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges, "Recovery bytes are already autosaved, not saved to the original")
        #expect(try String(contentsOf: original.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Original saved model"))
    }

    @Test func backgroundDirtyQueriesMirrorPendingDraftLifetimes() async throws {
        let document = PackageProbeDocument()
        defer { document.close() }
        var terrain: PendingTerrainEdit? = PendingTerrainEdit()
        var legacy: PendingDocumentEdit? = PendingDocumentEdit()
        terrain?.set(in: document.terrainEdits, validate: {}, commit: {}, discard: {})
        // Replacing the same draft's callbacks must not accumulate registrations.
        terrain?.set(in: document.terrainEdits, validate: {}, commit: {}, discard: {})
        legacy?.set(in: document.pendingEdits, phase: .text, action: {})
        var state = await Task.detached { (document.isDocumentEdited, document.hasUnautosavedChanges) }.value
        #expect(state.0 && state.1)
        terrain?.clear()
        state = await Task.detached { (document.isDocumentEdited, document.hasUnautosavedChanges) }.value
        #expect(state.0 && state.1, "Clearing terrain must not clear another pending inspector")
        legacy?.cancel()
        state = await Task.detached { (document.isDocumentEdited, document.hasUnautosavedChanges) }.value
        #expect(!state.0 && !state.1)
        terrain?.set(in: document.terrainEdits, validate: {}, commit: {}, discard: {})
        weak var releasedTerrain = terrain
        terrain = nil
        #expect(releasedTerrain == nil)
        state = await Task.detached { (document.isDocumentEdited, document.hasUnautosavedChanges) }.value
        #expect(!state.0 && !state.1, "The weak registry must not keep a released view dirty")
        legacy?.set(in: document.pendingEdits, phase: .style, action: {})
        weak var releasedLegacy = legacy
        legacy = nil
        #expect(releasedLegacy == nil)
        state = await Task.detached { (document.isDocumentEdited, document.hasUnautosavedChanges) }.value
        #expect(!state.0 && !state.1)
    }

    @Test func appKitAbandonsFailedCandidateWithoutReplacingSavedPackage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("atomic.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        try document.engine.newProject(name: "Must not replace saved map")
        document.markDocumentNonUndoableChange()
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

    @Test(arguments: [false, true])
    func focusedNumberKeepsTextAndSelectionAcrossAutosave(timerDelegate: Bool) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("focused-number.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.setUndoableProjectName("Number 370.0")
        try await save(document, to: package, operation: .saveOperation)
        try await settleAcceptedCommand(document)
        let model = FocusedNumberProbe(document: document, value: 370)
        let (window, host) = numberHost(model)
        defer { model.discard(); window.close() }
        let field = try await numberField(host)
        field.selectText(nil)
        let editor = try #require(field.currentEditor() as? NSTextView)
        try await settleNumberHost(host)
        editor.insertText("3", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        #expect(model.value == 3 && model.draft.isDirty)
        #expect(editor.string == "3" && editor.selectedRange() == NSRange(location: 1, length: 0))
        let retired = model.draft.fieldCallbacks()
        let beforeBody = model.bodyUpdates
        try await numberAutosave(document, timerDelegate: timerDelegate)
        // Observe beyond the synchronous acceptance and subsequent SwiftUI
        // delivery. The regression was a later binding refresh/caret shift.
        for _ in 0..<3 {
            try await settleNumberHost(host)
            #expect(model.bodyUpdates > beforeBody && model.lastReadText == "3.0",
                    "The hidden host must deliver the accepted parent/binding update")
            #expect(field.currentEditor() === editor)
            #expect(window.firstResponder === editor)
            #expect(editor.string == "3")
            #expect(editor.selectedRange() == NSRange(location: 1, length: 0))
        }
        #expect(model.accepted == [3])
        #expect(!model.draft.isDirty && !document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Number 3.0"))
        // A clean retained spelling is presentation, not another pending edit.
        let writes = document.probe.writeCount
        try await numberAutosave(document, timerDelegate: timerDelegate)
        #expect(document.probe.writeCount == writes && model.accepted == [3])
        retired.perform { model.number("-") }
        #expect(!model.draft.isDirty && model.draft.errors.isEmpty)

        // Do not select or reposition the caret: continue at the actual native
        // insertion point left by autosave, just like the failing product case.
        editor.insertText("8", replacementRange: editor.selectedRange())
        editor.insertText("0", replacementRange: editor.selectedRange())
        #expect(editor.string == "380")
        #expect(model.value == 380 && model.draft.isDirty)
        #expect(document.hasUnautosavedChanges)
        try await numberAutosave(document, timerDelegate: timerDelegate)
        try await settleNumberHost(host)
        #expect(model.accepted == [3, 380], "Continued typing creates a new accepted command")
        #expect(editor.string == "380" && editor.selectedRange() == NSRange(location: 3, length: 0))
        #expect(!document.hasUnautosavedChanges)
        let reopened = PackageProbeDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        #expect(try reopened.engine.projectJson().contains("Number 380.0"))
        try await finishUndoEvent(document)
        try #require(document.undoManager).undo()
        #expect(try document.engine.projectJson().contains("Number 3.0"))
        try #require(document.undoManager).redo()
        #expect(try document.engine.projectJson().contains("Number 380.0"))
    }

    @Test func focusedNumberRefusalCancelAndCleanSemanticReplacementRetireText() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("focused-number-reset.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.setUndoableProjectName("Number 370.0")
        try await save(document, to: package, operation: .saveOperation)
        try await settleAcceptedCommand(document)
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        let model = FocusedNumberProbe(document: document, value: 370)
        let (window, host) = numberHost(model)
        defer { model.discard(); window.close() }
        var field = try await numberField(host)
        field.selectText(nil)
        var editor = try #require(field.currentEditor() as? NSTextView)
        try await settleNumberHost(host)
        let invalidField = model.draft.fieldCallbacks()
        editor.insertText("-", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        do { try await autosave(document); Issue.record("Focused invalid text must refuse autosave") }
        catch { }
        try await settleNumberHost(host)
        #expect(editor.string == "-" && editor.selectedRange() == NSRange(location: 1, length: 0))
        #expect(model.draft.isDirty && model.accepted.isEmpty)
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        model.discard()
        try await settleNumberHost(host)
        field = try await numberField(host)
        #expect(field.stringValue == "370.0")
        invalidField.perform { model.number("-") }
        #expect(!model.draft.isDirty && model.draft.errors.isEmpty)

        field.selectText(nil)
        editor = try #require(field.currentEditor() as? NSTextView)
        try await settleNumberHost(host)
        editor.insertText("03", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        try await autosave(document)
        try await settleNumberHost(host)
        #expect(editor.string == "03" && !model.draft.isDirty)
        let cleanField = model.draft.fieldCallbacks()
        // Same ID and same numeric value, but a different authoritative model
        // incarnation/row. Equality alone cannot detect this replacement.
        model.replacePresentation(value: 3)
        try await settleNumberHost(host)
        field = try await numberField(host)
        #expect(field.stringValue == "3.0")
        #expect(model.draft.nativeFieldRevision != cleanField.nativeRevision)
        cleanField.perform { model.number("999") }
        #expect(model.value == 3 && !model.draft.isDirty)

        field.selectText(nil)
        editor = try #require(field.currentEditor() as? NSTextView)
        try await settleNumberHost(host)
        editor.insertText("03", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        try await autosave(document)
        try await settleNumberHost(host)
        // A sibling ColorPicker/slider can change the value of a clean active
        // numeric field without replacing its semantic row. It must win over
        // the old spelling, without a synthetic binding edit.
        let acceptedBeforeOtherControl = model.accepted
        model.changeFromOtherControl(4)
        try await settleNumberHost(host)
        #expect(editor.string == "4.0")
        #expect(model.accepted == acceptedBeforeOtherControl)
        try await autosave(document)
        #expect(model.accepted == acceptedBeforeOtherControl + [4])
    }

    @Test func focusedNumberAdoptsSiblingValueWhenAutosaveClearsEarlierRawText() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("focused-number-sibling.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.setUndoableProjectName("Number 0.5")
        try await save(document, to: package, operation: .saveOperation)
        try await settleAcceptedCommand(document)
        let model = FocusedNumberProbe(document: document, value: 0.5)
        let (window, host) = numberHost(model)
        defer { model.discard(); window.close() }
        let field = try await numberField(host)
        field.selectText(nil)
        let editor = try #require(field.currentEditor() as? NSTextView)
        try await settleNumberHost(host)
        editor.insertText("0.30", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        #expect(model.value == 0.3 && model.draft.isDirty)
        // A tint ColorPicker can update alpha while the numeric draft still
        // owns its raw spelling. Value changes now; text clears only on save.
        model.changeFromOtherControl(0.4)
        try await settleNumberHost(host)
        #expect(model.value == 0.4 && editor.string == "0.30")
        #expect(model.accepted.isEmpty)
        try await autosave(document)
        try await settleNumberHost(host)
        #expect(field.currentEditor() === editor && window.firstResponder === editor)
        #expect(editor.string == "0.4", "A text-only acceptance update must adopt the authoritative value")
        #expect(model.accepted == [0.4] && !model.draft.isDirty)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Number 0.4"))
        let writes = document.probe.writeCount
        try await autosave(document)
        #expect(document.probe.writeCount == writes && model.accepted == [0.4])
    }

    private func numberHost(_ model: FocusedNumberProbe) -> (NSWindow, NSHostingView<FocusedNumberProbeView>) {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 120),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: FocusedNumberProbeView(model: model))
        host.frame = NSRect(x: 0, y: 0, width: 420, height: 120)
        window.contentView = host
        // Never order the test window front or launch the application. Exercise
        // the real production SwiftUI control and its AppKit field editor.
        return (window, host)
    }

    private func numberField(_ host: NSView) async throws -> NSTextField {
        func find(_ view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            for child in view.subviews { if let field = find(child) { return field } }
            return nil
        }
        let deadline = ContinuousClock.now + .seconds(2)
        while ContinuousClock.now < deadline {
            host.layoutSubtreeIfNeeded()
            if let field = find(host) { return field }
            try await Task.sleep(for: .milliseconds(10))
        }
        return try #require(find(host), "The production numeric field must exist; do not skip this gate")
    }

    private func settleNumberHost(_ host: NSView) async throws {
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(30))
        host.layoutSubtreeIfNeeded()
        host.displayIfNeeded()
    }

    private func numberAutosave(_ document: PackageProbeDocument, timerDelegate: Bool) async throws {
        if !timerDelegate { try await autosave(document); return }
        let delegate = CloseApprovalProbe()
        var result: Bool?
        delegate.completion = { result = $0 }
        document.autosave(withDelegate: delegate,
                          didAutosave: #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:)),
                          contextInfo: nil)
        let deadline = ContinuousClock.now + .seconds(3)
        while result == nil && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        try #require(result == true, "Timer/delegate autosave must finish successfully")
        #expect(delegate.callbacks == 1)
    }

    @Test func autosaveFlushesAnOtherwiseCleanDraftBeforeTestingDirtyState() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("autosave.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            do { try document.engine.newProject(name: "Pending autosave draft") }
            catch { Issue.record("The quiescent draft fixture refused replacement: \(error)") }
            document.markDocumentNonUndoableChange()
        }
        // Drafts must participate in Quit/autosave discovery before they have
        // registered an Undo entry; preflight still controls their acceptance.
        #expect(document.hasUnautosavedChanges)
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            try document.engine.newProject(name: "Pending autosave draft and terrain")
            document.markDocumentNonUndoableChange()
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
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        // Save completion can resume this async test before AppKit has left
        // its enclosing activity. Finish setup through the public queue before
        // creating the draft. There is intentionally no yield between accepting
        // that draft inside canClose and invoking inherited close approval.
        var setupReleased = false
        document.performActivity(withSynchronousWaiting: false) { finish in
            finish()
            setupReleased = true
        }
        let setupDeadline = ContinuousClock.now + .seconds(3)
        while !setupReleased && ContinuousClock.now < setupDeadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(setupReleased, "Initial setup Save must release its AppKit activity")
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

        // Separate native gestures arrive in separate events. Let AppKit close
        // each event group normally rather than forcing that close from inside
        // the command's Save/Close preflight. Each gesture is still one Undo.
        try await finishUndoEvent(document)
        document.setUndoableProjectName("First gesture")
        try await finishUndoEvent(document)
        document.setUndoableProjectName("Second gesture")
        try await finishUndoEvent(document)
        undo.undo()
        #expect(try document.engine.projectJson().contains("First gesture"))
        undo.undo()
        #expect(try document.engine.projectJson().contains("Terrain registered with Undo"))
        #expect(!document.isDocumentEdited)
    }

    @Test(arguments: ["terrain", "legacy"])
    func savingAcceptedSnapshotRetainsDraftBegunAfterCapture(kind: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("later-draft.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let first = PendingTerrainEdit()
        first.set(in: document.terrainEdits, validate: {}, commit: {
            document.setUndoableProjectName("First accepted draft")
        }, discard: {})
        // This test holds a background write to inspect a later draft, not
        // immediate preflight timing. Finish the accepted gesture and AppKit's
        // safety work before installing an artificial I/O gate.
        try document.flushPendingDocumentEdits()
        try await settleAcceptedCommand(document)
        document.probe.holdNextCapture()
        defer { document.probe.releaseCapture() }
        let result = PackageSaveCompletionProbe()
        document.autosave(withImplicitCancellability: false) { result.complete($0) }
        try await waitForCapture(document)
        let laterTerrain = PendingTerrainEdit()
        let laterLegacy = PendingDocumentEdit()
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
        document.probe.releaseCapture()
        try await waitForCompletion(result)
        #expect(result.error == nil)
        #expect(document.probe.writeCount == 2)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("First accepted draft"))
        #expect(!first.isPending)
        if kind == "terrain" {
            #expect(laterTerrain.isPending)
            #expect(document.hasUnautosavedChanges)
        } else {
            #expect(document.pendingEdits.hasPendingEdits)
        }
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges)
        try await autosave(document)
        #expect(document.probe.writeCount == 3)
        #expect(!document.hasUnautosavedChanges)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Later edit"))
    }

    @Test func writeAcknowledgesCapturedStateWithoutErasingNewerCommand() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("concurrent-command.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        document.setUndoableProjectName("Captured command")
        try await settleAcceptedCommand(document)
        document.probe.holdNextCapture()
        defer { document.probe.releaseCapture() }
        let result = PackageSaveCompletionProbe()
        document.save(to: package, ofType: type, for: .saveOperation) { result.complete($0) }
        try await waitForCapture(document)
        document.setUndoableProjectName("Newer command")
        document.probe.releaseCapture()
        try await waitForCompletion(result)
        #expect(result.error == nil)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Captured command"))
        #expect(try document.engine.projectJson().contains("Newer command"))
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges)
        try await settleAcceptedCommand(document)
        document.undoManager?.undo()
        #expect(try document.engine.projectJson().contains("Captured command"))
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
        document.undoManager?.redo()
        #expect(document.isDocumentEdited)
        try await autosave(document)
        #expect(!document.isDocumentEdited)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Newer command"))
    }

    @Test func checkpointIgnoresDelayedCountsAndUndoCannotEraseImportedAssets() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("logical-state.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        document.setUndoableProjectName("Saved command")
        try await autosave(document)
        // AppKit may deliver this after its autosave-safety activity completes.
        // It reports the already accepted command; it is not a second edit.
        document.updateChangeCount(.changeDone)
        #expect(!document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
        document.setUndoableProjectName("Temporary command")
        document.undoManager?.undo()
        #expect(!document.isDocumentEdited)
        document.undoManager?.redo()
        document.markDocumentNonUndoableChange() // importSymbol's explicit mark
        document.undoManager?.undo()
        #expect(try document.engine.projectJson().contains("Saved command"))
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges)
        try await autosave(document)
        #expect(!document.isDocumentEdited)
    }

    @Test(arguments: [NSDocument.SaveOperationType.saveToOperation, .autosaveElsewhereOperation])
    func copiesAndRecoveryAutosavesPreserveOriginalDirtyCheckpoint(operation: NSDocument.SaveOperationType) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("original.bcarto")
        let copy = directory.appendingPathComponent("elsewhere.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let original = try Data(contentsOf: package.appendingPathComponent("project.json"))
        document.setUndoableProjectName("Copy only edit")
        try await save(document, to: copy, operation: operation)
        #expect(document.fileURL == package)
        #expect(document.isDocumentEdited)
        #expect(document.hasUnautosavedChanges == (operation == .saveToOperation))
        #expect(try Data(contentsOf: package.appendingPathComponent("project.json")) == original)
        #expect(try String(contentsOf: copy.appendingPathComponent("project.json"), encoding: .utf8)
            .contains("Copy only edit"))
    }

    @Test func readResetsIncarnationAndRecoveredContentsRemainUnsaved() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("read-reset.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        document.setUndoableProjectName("Old incarnation command")
        let oldToken = document.changeCountToken(for: .saveOperation)
        try document.read(from: package, ofType: type)
        #expect(!document.isDocumentEdited)
        document.updateChangeCount(withToken: oldToken, for: .saveOperation)
        #expect(!document.isDocumentEdited)
        document.updateChangeCount(.changeReadOtherContents)
        #expect(document.isDocumentEdited)
        #expect(!document.hasUnautosavedChanges)
        // A framework bookkeeping clear must not manufacture a saved model.
        document.updateChangeCount(.changeCleared)
        #expect(document.isDocumentEdited)
        try await save(document, to: package, operation: .saveOperation)
        #expect(!document.isDocumentEdited)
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
        document.markDocumentNonUndoableChange()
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
        document.markDocumentNonUndoableChange()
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

    @Test(arguments: ["file presenter", "delegate Save", "delegate URL"], ["accepted", "pending"])
    func alternateSaveEntriesCompleteAndReleaseTheirActivity(route: String, state: String) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = directory.appendingPathComponent("alternate-save.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let expectedName = "\(route) \(state) edit"
        let draft = PendingTerrainEdit()
        if state == "accepted" {
            document.setUndoableProjectName(expectedName)
        } else {
            draft.set(in: document.terrainEdits, validate: {}, commit: {
                document.setUndoableProjectName(expectedName)
            }, discard: {})
        }

        // These public AppKit entrances bypass save(_:), and the file-presenter
        // path also bypasses the timer's delegate-autosave entrance. Exercise
        // their real dispatch instead of simulating a parent activity ourselves.
        let result = PackageSaveCompletionProbe()
        let delegate = CloseApprovalProbe()
        delegate.completion = { success in
            result.complete(success ? nil : CocoaError(.fileWriteUnknown))
        }
        let context = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
        defer { context.deallocate() }
        let selector = #selector(CloseApprovalProbe.document(_:shouldClose:contextInfo:))
        switch route {
        case "file presenter":
            document.savePresentedItemChanges { error in result.complete(error) }
        case "delegate Save":
            document.save(withDelegate: delegate, didSave: selector, contextInfo: context)
        default:
            document.save(to: package, ofType: type, for: .saveOperation,
                          delegate: delegate, didSave: selector, contextInfo: context)
        }
        let deadline = ContinuousClock.now + .seconds(3)
        while result.callbacks == 0 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(result.callbacks == 1, "\(route) must complete; it must not wait behind its own AppKit activity")
        #expect(result.error == nil)
        if route != "file presenter" {
            #expect(delegate.callbacks == 1)
            #expect(delegate.lastDocument === document)
            #expect(delegate.lastContext == context)
        }
        var activityReleased = false
        document.performActivity(withSynchronousWaiting: false) { done in
            done()
            activityReleased = true
        }
        let releaseDeadline = ContinuousClock.now + .seconds(3)
        while !activityReleased && ContinuousClock.now < releaseDeadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(activityReleased, "\(route) must release its activity after completing")
        #expect(result.callbacks == 1)
        #expect(!draft.isPending)
        #expect(!document.hasUnautosavedChanges)
        #expect(document.probe.writeCount == 2)
        #expect(document.probe.usedBackgroundWriter)
        #expect(try String(contentsOf: package.appendingPathComponent("project.json"), encoding: .utf8)
            == document.engine.projectJson())
        #expect(try document.engine.projectJson().contains(expectedName))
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
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            do { try document.engine.newProject(name: "Draft saved before close approval") }
            catch { Issue.record("The quiescent draft fixture refused replacement: \(error)") }
            document.markDocumentNonUndoableChange()
        }
        #expect(document.hasUnautosavedChanges)
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            try document.engine.newProject(name: "Draft saved before close approval including terrain")
            document.markDocumentNonUndoableChange()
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
            do { try document.engine.newProject(name: "Pending duplicate draft") }
            catch { Issue.record("The quiescent draft fixture refused replacement: \(error)") }
            document.markDocumentNonUndoableChange()
        }
        let terrain = PendingTerrainEdit()
        var terrainCommits = 0
        terrain.set(in: document.terrainEdits, validate: {}, commit: {
            terrainCommits += 1
            try document.engine.newProject(name: "Pending duplicate draft and terrain")
            document.markDocumentNonUndoableChange()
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
        document.markDocumentNonUndoableChange()
        try await save(document, to: package, operation: .saveOperation)
        let original = try document.engine.projectJson()
        try document.engine.newProject(name: "Unwanted committed changes")
        document.markDocumentNonUndoableChange()
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            commits += 1
            do { try document.engine.newProject(name: "Stale draft must not return") }
            catch { Issue.record("The quiescent draft fixture refused replacement: \(error)") }
            document.markDocumentNonUndoableChange()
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
        document.markDocumentNonUndoableChange()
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
            try document.engine.newProject(name: "Corrected terrain draft")
            document.markDocumentNonUndoableChange()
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
        document.markDocumentNonUndoableChange()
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
        // Revert restores the content; the revision moves on (#496).
        #expect(try withoutRevision(document.engine.projectJson()) == withoutRevision(original))
        #expect(document.engine.revision() == 1)
        register()
        document.close()
        try document.flushPendingDocumentEdits()
        #expect(discarded == 2)
        #expect(committed == 0)
        #expect(document.probe.writeCount == 1)
    }

    // MARK: - Document identity across saves (#496)

    /// Save As of a saved document writes a copy with its own id, the
    /// original's as parent, and the open document becomes that copy; the
    /// original package keeps its id, and later saves go to the copy only.
    @Test func saveAsOfASavedDocumentForksItsIdentityAndKeepsTheOriginalPackage() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        // The first save of an untitled document keeps its id.
        try await save(document, to: first, operation: .saveAsOperation)
        #expect(document.engine.documentId() == original)
        #expect(try identity(of: first) == Identity(id: original, parent: nil))

        let revision = document.engine.revision()
        document.markDocumentNonUndoableChange()
        try await save(document, to: copy, operation: .saveAsOperation)
        #expect(document.fileURL == copy)
        let forked = document.engine.documentId()
        #expect(forked != original)
        #expect(document.engine.parentDocumentId() == original)
        #expect(document.engine.revision() == revision + 1)
        #expect(try identity(of: copy) == Identity(id: forked, parent: original))
        #expect(try identity(of: first) == Identity(id: original, parent: nil))

        document.markDocumentNonUndoableChange()
        try await save(document, to: copy, operation: .saveOperation)
        #expect(document.engine.documentId() == forked, "a plain save keeps the copy's id")
        #expect(try identity(of: copy) == Identity(id: forked, parent: original))
        #expect(try identity(of: first) == Identity(id: original, parent: nil))
    }

    /// A Save As that fails leaves the open document's identity alone, so
    /// the next save of the original writes the original's id.
    @Test func aFailedSaveAsKeepsTheIdentity() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveOperation)
        let revision = document.engine.revision()
        document.markDocumentNonUndoableChange()
        document.probe.failAfterWriting = true
        do {
            try await save(document, to: copy, operation: .saveAsOperation)
            Issue.record("The injected write failure must be reported")
        } catch { }
        document.probe.failAfterWriting = false
        #expect(document.fileURL == first)
        #expect(document.engine.documentId() == original)
        #expect(document.engine.parentDocumentId() == nil)
        #expect(document.engine.revision() == revision)
        #expect(!FileManager.default.fileExists(atPath: copy.path))
        try await save(document, to: first, operation: .saveOperation)
        #expect(try identity(of: first) == Identity(id: original, parent: nil))
    }

    /// Save To writes a copy with its own id; the open document stays
    /// where it is, with its own.
    @Test func saveToWritesACopyWithItsOwnIdentity() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let exported = directory.appendingPathComponent("exported.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveOperation)
        try await save(document, to: exported, operation: .saveToOperation)
        #expect(document.fileURL == first)
        #expect(document.engine.documentId() == original)
        #expect(document.engine.parentDocumentId() == nil)
        let written = try identity(of: exported)
        #expect(written.id != original)
        #expect(written.parent == original)
        #expect(try identity(of: first) == Identity(id: original, parent: nil))
    }

    /// An untitled document that was autosaved elsewhere still keeps its id
    /// on its first save: the policy asks whether it has a saved location,
    /// not whether AppKit passes an original contents URL.
    @Test func theFirstSaveAfterAnAutosaveKeepsTheIdentity() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await autosave(document)
        #expect(document.fileURL == nil)
        #expect(document.autosavedContentsFileURL != nil)
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveAsOperation)
        #expect(document.engine.documentId() == original)
        #expect(try identity(of: first) == Identity(id: original, parent: nil))
    }

    @Test func theIdentityPolicyForksOnlyCopies() {
        let copies: [(NSDocument.SaveOperationType, Bool, Bool)] = [
            (.saveOperation, true, false), (.saveOperation, false, false),
            (.saveAsOperation, true, true), (.saveAsOperation, false, false),
            (.saveToOperation, true, true), (.saveToOperation, false, true),
            (.autosaveInPlaceOperation, true, false), (.autosaveElsewhereOperation, false, false),
            (.autosaveAsOperation, false, false),
        ]
        for (operation, saved, forks) in copies {
            #expect(DocumentIdentitySaves.writesCopy(operation, hasSavedLocation: saved) == forks,
                    "\(operation.rawValue) saved: \(saved)")
        }
    }

    /// A duplicate reads the original's contents, then takes its own id.
    @Test func aDuplicateGetsItsOwnIdentity() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveOperation)
        let duplicate = PackageProbeDocument()
        defer { duplicate.close() }
        try duplicate.read(from: first, ofType: type)
        #expect(duplicate.engine.documentId() == original)
        #expect(DocumentIdentitySaves.didDuplicate(duplicate.engine, of: document.engine))
        #expect(duplicate.engine.documentId() != original)
        #expect(duplicate.engine.parentDocumentId() == original)
        #expect(document.engine.documentId() == original)
    }

    // MARK: - Per-operation identity saves (#520)

    /// The writer unblocks user interaction, so an autosave can start, write
    /// and finish inside a Save As. Each decision follows its own operation:
    /// the autosave writes the engine's identity and adopts nothing, and the
    /// Save As still writes its fork and adopts it only when it succeeded.
    /// "inside": the autosave starts after the Save As captured its copy;
    /// "across": it starts before the Save As captures; "failed": as
    /// "inside", but the Save As fails.
    @Test(arguments: ["inside", "across", "failed"])
    func identityStateIsPerOperation(ordering: String) throws {
        let engine = Engine()
        try engine.newProject(name: "Per-operation identity")
        let original = engine.documentId()
        let saves = DocumentIdentitySaves()
        let autosave = NSDocument.SaveOperationType.autosaveInPlaceOperation
        let saveAs: PreparedPackageContents
        let autosaved: PreparedPackageContents
        saves.willSave(.saveAsOperation, hasSavedLocation: true)
        if ordering == "across" {
            saves.willSave(autosave, hasSavedLocation: true)
            autosaved = try saves.contents(for: autosave, engine: engine)
            saveAs = try saves.contents(for: .saveAsOperation, engine: engine)
        } else {
            saveAs = try saves.contents(for: .saveAsOperation, engine: engine)
            saves.willSave(autosave, hasSavedLocation: true)
            autosaved = try saves.contents(for: autosave, engine: engine)
        }
        #expect(autosaved.documentId() == original, "an autosave never writes a fork")
        #expect(autosaved.parentDocumentId() == nil)
        #expect(saveAs.documentId() != original, "an autosave never consumes the Save As fork")
        #expect(saveAs.parentDocumentId() == original)
        #expect(!saves.didSave(autosave, error: nil, engine: engine), "an autosave adopts nothing")
        #expect(engine.documentId() == original)
        let failed = ordering == "failed"
        let adopted = saves.didSave(.saveAsOperation,
                                    error: failed ? CocoaError(.fileWriteUnknown) : nil,
                                    engine: engine)
        if failed {
            #expect(!adopted)
            #expect(engine.documentId() == original)
            #expect(engine.parentDocumentId() == nil)
        } else {
            #expect(adopted, "an autosave never clears the Save As adoption")
            #expect(engine.documentId() == saveAs.documentId())
            #expect(engine.parentDocumentId() == original)
        }
        // Nothing is left over for a later save to adopt or fork from.
        let later = try saves.contents(for: .saveOperation, engine: engine)
        #expect(later.documentId() == engine.documentId())
        #expect(!saves.didSave(.saveOperation, error: nil, engine: engine))
        #expect(!saves.didSave(.saveAsOperation, error: nil, engine: engine))
    }

    /// The same overlap through AppKit: an edit and an autosave while a Save
    /// As to `copy` holds its writer. A and B never share an id.
    @Test func anAutosaveDuringASaveAsLeavesTheOriginalAndTheCopyWithDifferentIds() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let copy = directory.appendingPathComponent("copy.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveOperation)
        #expect(try identity(of: first) == Identity(id: original, parent: nil))

        document.markDocumentNonUndoableChange()
        document.probe.holdNextCapture()
        defer { document.probe.releaseCapture() }
        let saveAsResult = PackageSaveCompletionProbe()
        document.save(to: copy, ofType: type, for: .saveAsOperation) { saveAsResult.complete($0) }
        try await waitForCapture(document)
        let callbacks = document.saveCallbacks
        document.markDocumentNonUndoableChange()
        let autosaveResult = PackageSaveCompletionProbe()
        document.autosave(withImplicitCancellability: false) { autosaveResult.complete($0) }
        // Give AppKit the chance to run the autosave mid-write.
        try await Task.sleep(for: .milliseconds(200))
        // saveCallbacks - callbacks == 1: AppKit ran the autosave's save(to:)
        // while the Save As writer was held; 0: it queued the autosave behind
        // the Save As. Only the identity invariant is asserted, either way;
        // hostless on macOS 27.0.1 AppKit queued it (0).
        let autosaveRanMidWrite = document.saveCallbacks - callbacks == 1
        print("#520 autosave during Save As: save(to:) ran mid-write: \(autosaveRanMidWrite)")
        document.probe.releaseCapture()
        try await waitForCompletion(saveAsResult)
        try await waitForCompletion(autosaveResult)
        #expect(saveAsResult.error == nil)
        #expect(autosaveResult.error == nil)
        #expect(document.fileURL == copy)
        let forked = document.engine.documentId()
        #expect(forked != original)
        #expect(document.engine.parentDocumentId() == original)
        #expect(try identity(of: copy) == Identity(id: forked, parent: original))
        #expect(try identity(of: first) == Identity(id: original, parent: nil))

        document.markDocumentNonUndoableChange()
        try await save(document, to: copy, operation: .saveOperation)
        #expect(document.engine.documentId() == forked)
        #expect(try identity(of: copy) == Identity(id: forked, parent: original))
        #expect(try identity(of: first) == Identity(id: original, parent: nil))
    }

    /// NSDocument.duplicate() writes its copy without save(to:). Whichever
    /// operation AppKit passes, the duplicate forks exactly once, from the
    /// original's id. super.duplicate() fails hostless at document-controller
    /// registration, so the written copy and the helper on both possible
    /// shapes are tested here; the end-to-end Duplicate is a native check.
    @Test func duplicateWritesExactlyOneFork() async throws {
        let directory = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = directory.appendingPathComponent("first.bcarto")
        let exported = directory.appendingPathComponent("exported.bcarto")
        let document = PackageProbeDocument()
        defer { document.close() }
        document.fileType = type
        let original = document.engine.documentId()
        document.markDocumentNonUndoableChange()
        try await save(document, to: first, operation: .saveOperation)

        document.probe.failAfterWriting = true
        do {
            _ = try document.duplicate()
            Issue.record("Duplicate must reach the sentinel write failure")
        } catch {
            document.willNotPresentError(error)
        }
        document.probe.failAfterWriting = false
        let operation = try #require(document.probe.lastOperation)
        // Hostless on macOS 27.0.1 this is .autosaveElsewhereOperation (3):
        // the copy keeps the original's id and didDuplicate forks it.
        print("#520 NSDocument.duplicate() wrote with save operation \(operation.rawValue)")
        let written = try identity(ofProject: Data(try #require(document.probe.lastProject).utf8))
        #expect((written.id == original && written.parent == nil)
                    || (written.id != original && written.parent == original),
                "operation \(operation.rawValue) wrote \(written)")
        #expect(document.engine.documentId() == original)

        // A copy the write already forked (Save To) is not forked again.
        try await save(document, to: exported, operation: .saveToOperation)
        let forkedCopy = PackageProbeDocument()
        defer { forkedCopy.close() }
        try forkedCopy.read(from: exported, ofType: type)
        #expect(!DocumentIdentitySaves.didDuplicate(forkedCopy.engine, of: document.engine))
        #expect(forkedCopy.engine.documentId() != original)
        #expect(forkedCopy.engine.parentDocumentId() == original)

        // A copy written with the original's id forks once.
        let sameCopy = PackageProbeDocument()
        defer { sameCopy.close() }
        try sameCopy.read(from: first, ofType: type)
        #expect(DocumentIdentitySaves.didDuplicate(sameCopy.engine, of: document.engine))
        #expect(sameCopy.engine.documentId() != original)
        #expect(sameCopy.engine.parentDocumentId() == original)
        #expect(!DocumentIdentitySaves.didDuplicate(sameCopy.engine, of: document.engine),
                "a second call does not fork again")
        #expect(sameCopy.engine.parentDocumentId() == original)

        #expect(document.engine.documentId() == original)
        #expect(document.engine.parentDocumentId() == nil)
    }

    private struct Identity: Equatable {
        var id: String
        var parent: String?
    }

    private func identity(of package: URL) throws -> Identity {
        try identity(ofProject: Data(contentsOf: package.appendingPathComponent("project.json")))
    }

    private func identity(ofProject data: Data) throws -> Identity {
        let object = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        return Identity(id: try #require(object["document_id"] as? String),
                        parent: object["parent_document_id"] as? String)
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    private func waitForCapture(_ document: PackageProbeDocument) async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while !document.probe.captureIsHeld && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(document.probe.captureIsHeld, "Background writer must reach its immutable capture")
    }

    private func finishUndoEvent(_ document: PackageProbeDocument) async throws {
        let undo = try #require(document.undoManager)
        let deadline = ContinuousClock.now + .seconds(3)
        while undo.groupingLevel != 0 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(undo.groupingLevel == 0, "AppKit must finish the previous gesture's event group")
    }

    private func settleAcceptedCommand(_ document: PackageProbeDocument) async throws {
        try await finishUndoEvent(document)
        // The event group can close before its autosave-safety activity has
        // finished. Queue a sentinel before the test deliberately holds I/O.
        var released = false
        document.performActivity(withSynchronousWaiting: false) { finish in
            finish()
            released = true
        }
        let deadline = ContinuousClock.now + .seconds(3)
        while !released && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(released, "Accepted gesture's AppKit safety activity must finish before held I/O")
    }

    private func waitForCompletion(_ result: PackageSaveCompletionProbe) async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while result.callbacks == 0 && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(result.callbacks == 1, "Save must complete exactly once")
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
@Observable
private final class FocusedNumberProbe {
    var value: Double
    private var committed: Double
    private(set) var accepted: [Double] = []
    @ObservationIgnored private(set) var bodyUpdates = 0
    @ObservationIgnored private(set) var lastReadText = ""
    func didRender() { bodyUpdates += 1 }
    func displayText() -> String {
        let current = draft.numberText("number", value: value)
        lastReadText = current
        return current
    }
    @ObservationIgnored private weak var document: PackageProbeDocument?
    @ObservationIgnored private let pending = PendingTerrainEdit()
    @ObservationIgnored lazy var draft = TerrainEditDraft(
        register: { [weak self] in self?.register() }, validate: {}, preview: {},
        commit: { [weak self] in try self?.commit() },
        cancel: { [weak self] in if let self { value = committed } })

    init(document: PackageProbeDocument, value: Double) {
        self.document = document
        self.value = value
        committed = value
    }

    private func register() {
        guard let document else { return }
        pending.set(in: document.terrainEdits,
                    validate: { [weak self] in try self?.draft.validate() },
                    commit: { [weak self] in try self?.draft.accept() },
                    discard: { [weak self] in self?.draft.discard() })
    }

    private func commit() throws {
        guard let document else { throw CocoaError(.fileWriteUnknown) }
        if value != committed {
            document.setUndoableProjectName("Number \(value)")
            committed = value
            accepted.append(value)
        }
        pending.clear()
    }

    func number(_ text: String) {
        draft.number("number", title: "Number", text: text) { value = $0 }
    }
    func flush() { try? document?.flushPendingDocumentEdits() }
    func discard() { pending.cancel(); draft.clear(); value = committed }
    func replacePresentation(value: Double) {
        pending.cancel()
        draft.clear()
        self.value = value
        committed = value
    }
    func changeFromOtherControl(_ value: Double) {
        draft.change("other-control") { self.value = value }
    }
}

private struct FocusedNumberProbeView: View {
    @Bindable var model: FocusedNumberProbe

    var body: some View {
        let _ = model.didRender()
        let field = model.draft.fieldCallbacks()
        TerrainNumberControl(title: "Number", unit: "", field: field, text: Binding(
            get: { model.displayText() },
            set: { text in field.perform { model.number(text) } }), value: model.value,
            valueChanged: { value in field.perform { model.number(String(value)) } },
            editingChanged: { editing in field.perform { if !editing { model.flush() } } },
            accept: { field.perform { model.flush() } },
            cancel: { field.perform { model.discard() } },
            requestFocus: model.draft.focusRequest == "number", focusSerial: model.draft.focusSerial)
            .id(field.nativeRevision)
            .padding()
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

/// NSFilePresenter's completion can arrive away from MainActor.
private final class PackageSaveCompletionProbe: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    private var failure: Error?
    var callbacks: Int { lock.withLock { count } }
    var error: Error? { lock.withLock { failure } }
    func complete(_ error: Error?) {
        lock.withLock { count += 1; failure = error }
    }
}

private final class PackageWriteProbe: @unchecked Sendable {
    private let lock = NSLock()
    private let captureGate = NSCondition()
    private var holdCapture = false
    private var captured = false
    func holdNextCapture() {
        captureGate.lock(); holdCapture = true; captured = false; captureGate.unlock()
    }
    var captureIsHeld: Bool {
        captureGate.lock(); defer { captureGate.unlock() }; return captured && holdCapture
    }
    func waitAfterCapture() throws {
        captureGate.lock()
        defer { captureGate.unlock() }
        captured = true
        // A blocked MainActor must never leave this test-owned writer held
        // indefinitely. This native-thread deadline fails the write/test even
        // when the async test cannot resume to run its release/defer.
        let deadline = Date(timeIntervalSinceNow: 3)
        while holdCapture {
            if !captureGate.wait(until: deadline) && holdCapture {
                holdCapture = false
                throw NSError(domain: "PackageWriteProbe", code: 1, userInfo: [
                    NSLocalizedDescriptionKey: "Test capture gate timed out before MainActor released the writer",
                ])
            }
        }
    }
    func releaseCapture() {
        captureGate.lock(); holdCapture = false; captureGate.broadcast(); captureGate.unlock()
    }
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
    private var operation: NSDocument.SaveOperationType?
    /// The operation AppKit passed to the latest `write(to:…)`.
    var lastOperation: NSDocument.SaveOperationType? { lock.withLock { operation } }
    func willWrite(_ saveOperation: NSDocument.SaveOperationType) {
        lock.withLock { operation = saveOperation }
    }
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
        do { try engine.newProject(name: name) }
        catch { Issue.record("The quiescent test fixture refused replacement: \(error)"); return }
        let transition = recordDocumentModelCommand()
        registerProjectNameTransition(previous: previous, next: name, transition: transition, undo: true)
    }
    private func registerProjectNameTransition(previous: String, next: String,
                                               transition: DocumentModelTransition, undo: Bool) {
        registerDocumentUndo(actionName: "Edit terrain") { manager in
            manager.registerUndo(withTarget: self) { target in
                target.undoProjectName = undo ? previous : next
                do { try target.engine.newProject(name: target.undoProjectName) }
                catch { Issue.record("The quiescent Undo fixture refused replacement: \(error)"); return }
                target.restoreDocumentModelState(transition, undo: undo)
                target.registerProjectNameTransition(previous: previous, next: next,
                                                     transition: transition, undo: !undo)
            }
        }
    }
    override class var autosavesInPlace: Bool { true }
    /// MapDocument's identity policy, through the same shared helper.
    let identitySaves = DocumentIdentitySaves()
    override func save(to url: URL, ofType typeName: String,
                       for saveOperation: NSDocument.SaveOperationType,
                       completionHandler: @escaping (Error?) -> Void) {
        saveCallbacks += 1
        identitySaves.willSave(saveOperation, hasSavedLocation: fileURL != nil)
        super.save(to: url, ofType: typeName, for: saveOperation) { [weak self] error in
            if let self { self.identitySaves.didSave(saveOperation, error: error, engine: self.engine) }
            completionHandler(error)
        }
    }
    /// MapDocument's Duplicate identity, through the same shared helper.
    override func duplicate() throws -> NSDocument {
        let copy = try super.duplicate()
        if let copy = copy as? PackageProbeDocument {
            DocumentIdentitySaves.didDuplicate(copy.engine, of: engine)
        }
        return copy
    }
    override func presentError(_ error: Error) -> Bool {
        presentedErrors += 1
        willNotPresentError(error)
        return false
    }
    nonisolated override init() { super.init(); try? engine.newProject(name: "Package probe") }
    nonisolated override class func canConcurrentlyReadDocuments(ofType typeName: String) -> Bool {
        typeName == "com.bettercartography.bcarto.project"
    }
    nonisolated override func read(from url: URL, ofType typeName: String) throws {
        try DocumentPackageIO.read(engine: engine, from: url)
        documentModelDidRead()
        probe.didRead()
    }
    nonisolated override func write(to url: URL, ofType typeName: String,
                                    for saveOperation: NSDocument.SaveOperationType,
                                    originalContentsURL original: URL?) throws {
        probe.willWrite(saveOperation)
        let contents = try identitySaves.contents(for: saveOperation, engine: engine)
        unblockUserInteraction()
        try probe.waitAfterCapture()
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

/// The distinct-URL recovery initializer invokes changeReadOtherContents on
/// AppKit's opening queue after read(from:), unlike the ordinary URL initializer.
nonisolated private func openRecoveredPackageProbeThroughObjectiveC(
    _ original: URL, recovery: URL, type: String
) throws -> PackageProbeDocument {
    #expect(!Thread.isMainThread)
    typealias Allocate = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>
    typealias Initialize = @convention(c) (AnyObject, Selector, NSURL, NSURL, NSString,
        AutoreleasingUnsafeMutablePointer<NSError?>?) -> Unmanaged<AnyObject>?
    let allocateSelector = NSSelectorFromString("alloc")
    let initializeSelector = NSSelectorFromString("initForURL:withContentsOfURL:ofType:error:")
    guard let allocateMethod = class_getClassMethod(PackageProbeDocument.self, allocateSelector),
          let initializeMethod = class_getInstanceMethod(PackageProbeDocument.self, initializeSelector) else {
        throw CocoaError(.fileReadUnknown)
    }
    let allocate = unsafeBitCast(method_getImplementation(allocateMethod), to: Allocate.self)
    let initialize = unsafeBitCast(method_getImplementation(initializeMethod), to: Initialize.self)
    let allocated = allocate(PackageProbeDocument.self, allocateSelector)
    var error: NSError?
    guard let initialized = initialize(allocated.takeUnretainedValue(), initializeSelector,
                                       original as NSURL, recovery as NSURL, type as NSString, &error) else {
        throw error ?? CocoaError(.fileReadUnknown) as NSError
    }
    guard let document = initialized.takeRetainedValue() as? PackageProbeDocument else {
        throw CocoaError(.fileReadUnknown)
    }
    return document
}

/// Project JSON without its revision, for comparing a document's content
/// across a revert, which moves the revision on (#496).
private func withoutRevision(_ json: String) throws -> NSDictionary {
    var object = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    object.removeValue(forKey: "revision")
    return object as NSDictionary
}
