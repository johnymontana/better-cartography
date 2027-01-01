// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct AgentComposerTests {
    @Test func catalogHandoffsRespectTheEditorAndPreserveRefusedDrafts() {
        let document = MapDocument()
        defer { document.close() }
        let chat = document.chatModel
        let rows = chat.rows
        let ask = AgentComposerPresentation()
        var openings: [String] = []
        ask.onAddSource = { openings.append($0); return false }
        let address = "https://example.org/ogc"
        chat.composer = "Add source: " + address
        #expect(ask.profile == nil && ask.allowsRequest(chat) && ask.canOpenCatalog(chat))
        #expect(ask.submitCatalogRoute(chat))
        #expect(openings == [address] && chat.composer == "Add source: " + address)
        ask.isPage = true
        chat.composer = address + "?token=example"
        #expect(ask.needsMapForCatalog(chat) && !ask.allowsRequest(chat))
        #expect(!ask.submitCatalogRoute(chat) && !ask.canOpenCatalog(chat))
        #expect(openings == [address] && chat.composer == address + "?token=example")
        ask.isPage = false
        #expect(ask.submitCatalogRoute(chat))
        #expect(openings == [address, ""])
        ask.onAddSource = { openings.append($0); return true }
        chat.composer = "Connect a folder"
        #expect(ask.allowsRequest(chat) && ask.submitCatalogRoute(chat))
        #expect(openings == [address, "", ""] && chat.composer.isEmpty)
        ask.onOpenDirectory = { openings.append($0); return true }
        chat.composer = "Get public trails here"
        ask.isPage = true
        #expect(!ask.allowsRequest(chat) && !ask.canOpenCatalog(chat))
        ask.isPage = false
        #expect(ask.allowsRequest(chat) && ask.canOpenCatalog(chat))
        #expect(ask.submitCatalogRoute(chat))
        #expect(openings.last == "trails" && chat.composer.isEmpty)
        let before = openings
        chat.composer = "MAP_KEY=" + String(repeating: "a", count: 32)
        #expect(!ask.allowsRequest(chat) && !ask.canOpenCatalog(chat))
        #expect(ask.submitCatalogRoute(chat) && openings == before)
        #expect(chat.rows == rows && !chat.busy)
    }

    @Test func askFollowsTheActiveEditorAndKeepsEachDocumentsDraft() async throws {
        _ = NSApplication.shared
        let a = MapDocument(), b = MapDocument()
        defer { a.close(); b.close() }
        let suite = "studio-ask-\(UUID())"
        let prefs = try #require(UserDefaults(suiteName: suite))
        defer { prefs.removePersistentDomain(forName: suite) }
        let one = MapWindowController(document: a, preferences: prefs)
        let two = MapWindowController(document: b, preferences: prefs)
        a.addWindowController(one)
        b.addWindowController(two)
        let original = one.inspector?.selectedTab
        #expect(!one.composerPresentation.isPresented)
        one.showAssistant(nil)
        #expect(one.composerPresentation.isPresented && one.inspector?.selectedTab == original)
        a.chatModel.composer = "Inspect Rivers"
        let layout = try #require(two.layoutWorkspace?.model)
        two.showLayout()
        if two.overlay != nil { two.dismissOverlay() }
        let manager = try #require(b.undoManager)
        manager.beginUndoGrouping()
        let added = layout.addPage(.a4, landscape: true)
        let frame = layout.addMapFrame()
        manager.endUndoGrouping()
        _ = try #require(added)
        let target = try #require(frame)
        #expect(two.switchStudio(to: .drawing))
        let revision = b.engine.revision()
        let command = NSMenuItem(title: "Ask", action: #selector(MapWindowController.askAssistant(_:)), keyEquivalent: "k")
        #expect(two.validateMenuItem(command))
        two.askAssistant(nil)
        let host = try #require(two.canvas?.assistantOverlay)
        for _ in 0..<5 { host.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(30)) }
        #expect(!host.isHiddenOrHasHiddenAncestor)
        let center = try #require(two.catalogWorkspace?.mapCenter)
        #expect(host.superview === center.view && host.frame == center.view.bounds)
        #expect(center.view.subviews.last === host)
        let field = try #require(composerFields(host).first)
        #expect(two.window?.firstResponder === field && field.string.isEmpty)
        #expect(layout.selection.ids == [target] && two.studio.mode == .drawing)
        let subject = try #require(two.composerPresentation.subject)
        let item = try #require(layout.selectedFrameItem)
        #expect(subject.title.contains(item.name) && subject.payload.selectedArtIDs == [target])
        #expect(subject.matches(b))
        b.chatModel.composer = "Inspect the frame"
        field.cancelOperation(nil)
        #expect(!two.composerPresentation.isPresented && two.isLayoutVisible)
        #expect(b.chatModel.composer == "Inspect the frame" && a.chatModel.composer == "Inspect Rivers")
        #expect(b.engine.revision() == revision && layout.selection.ids == [target])
        layout.setSelection([])
        #expect(!subject.matches(b))
        two.askAssistant(nil)
        #expect(two.composerPresentation.subject == subject)
        two.composerPresentation.onRefresh?()
        #expect(two.composerPresentation.subject?.payload.selectedArtIDs == [])
        let page = try #require(layout.selectedPage)
        #expect(two.composerPresentation.subject?.targets == ["setup:" + page.id])
        #expect(two.composerPresentation.subject?.boundary().allows(.object(["page_id": .string("other")])) == false)
        #expect(b.chatModel.composer == "Inspect the frame")
        #expect(two.switchStudio(to: .proof))
        #expect(!two.validateMenuItem(command))
    }

    @Test func presentationFocusAndHideDoNotChangeDocumentOrHostSelection() throws {
        let engine = Engine()
        let state = DocumentState(); state.refresh(from: engine)
        let before = try engine.projectJson()
        let presentation = AgentComposerPresentation()
        #expect(!presentation.isPresented && presentation.focusRequest == 0)
        presentation.showAndFocus()
        #expect(presentation.isPresented && presentation.focusRequest == 1)
        presentation.hide()
        #expect(!presentation.isPresented)
        presentation.showAndFocus()
        #expect(presentation.focusRequest == 2)
        #expect(try engine.projectJson() == before)
        #expect(engine.hostContextJson() == nil)
    }
}

extension AgentComposerTests {
    @Test func removedChipSendsWithoutSelectionAndCannotChangeWhileBusy() async throws {
        let backend = ChatPresentationBackend(); let chat = AgentChatModel(backend: backend)
        #expect(chat.includesSelection, "the live selection is attached by default")
        chat.includesSelection = false
        chat.composer = "Inspect this map"
        backend.holdPrepare = true
        chat.submitComposer()
        #expect(chat.composer.isEmpty && chat.busy)
        for _ in 0..<1_000 where backend.heldPrepare.isEmpty { await Task.yield() }
        #expect(backend.preparedAttachSelection == [false])
        chat.includesSelection = true
        #expect(!chat.includesSelection && !chat.canChangeIncludesSelection,
                "a running request keeps the choice it started with")
        backend.holdPrepare = false
        backend.heldPrepare.forEach { $0.resume() }; backend.heldPrepare = []
        for _ in 0..<1_000 where chat.busy { await Task.yield() }
        #expect(!chat.busy && chat.canChangeIncludesSelection)
        chat.includesSelection = true
        chat.composer = "Inspect the selected layer"
        chat.send()
        for _ in 0..<1_000 where chat.busy { await Task.yield() }
        #expect(backend.preparedAttachSelection == [false, true])
    }

    /// #507 × #508: in a mounted window Escape hides the focused composer first,
    /// then the permission question; it never answers it. The permission card's
    /// overlay sits above the composer and below resource recovery.
    @Test func mountedEscapeHidesFocusedComposerThenPermissionQuestion() async throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let backend = ChatPresentationBackend()
        backend.documentID = document.engine.documentLifecycleControl().documentId()
        backend.incarnation = UUID(uuidString: document.engine.documentLifecycleControl().incarnationId())
        backend.approvalDetails = .init(reasonCode: "policy.protected_layer", targets: ["l1"], summary: "")
        let chat = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(chat))
        let run = UUID()
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .stage(.waitingForApproval)))
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .approval(AgentToolCompletion(
            key: .init(runID: run, index: 1), operationID: "layer.opacity.set", arguments: .object([:]), expectedRevision: nil,
            outcome: .needsApproval(approvalID: "a1", effect: "reversible_edit", scope: "layer.opacity.set")))))
        let defaults = try #require(UserDefaults(suiteName: "507-508-escape-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let overlay = try #require(controller.canvas?.assistantOverlay)
        let canvas = try #require(controller.canvas?.view as? MapCanvasView)
        let permission = try #require(canvas.subviews.firstIndex { $0 is AgentPermissionHostingView })
        let composer = try #require(canvas.subviews.firstIndex { $0 === overlay })
        let recovery = try #require(canvas.subviews.firstIndex { $0 is CanvasResourceStatusView })
        #expect(composer < permission && permission < recovery)
        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let field = try #require(composerFields(overlay).first)
        #expect(controller.window?.firstResponder === field)
        #expect(chat.protectionQuestion != nil && chat.isPermissionQuestionVisible)
        field.cancelOperation(nil)
        #expect(!controller.composerPresentation.isPresented && chat.isPermissionQuestionVisible)
        #expect(canvas.onProposalEscape?() == true, "the canvas routes Escape to the window's owner")
        #expect(!chat.isPermissionQuestionVisible && chat.protectionQuestion != nil)
        #expect(chat.stage == .waitingForApproval, "Escape never denies")
        #expect(canvas.onProposalEscape?() == false, "nothing left for Escape to hide")
    }

    @Test func actualNativeComposerKeepsCaretTypingUndoAndDraftAcrossEscapeAndRefocus() async throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let backend = ChatPresentationBackend()
        backend.documentID = document.engine.documentLifecycleControl().documentId()
        backend.incarnation = UUID(uuidString: document.engine.documentLifecycleControl().incarnationId())
        let chat = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(chat))
        let defaults = try #require(UserDefaults(suiteName: "507-field-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let overlay = try #require(controller.canvas?.assistantOverlay)
        let canvas = try #require(controller.canvas?.view)
        let recovery = try #require(canvas.subviews.first { $0 is CanvasResourceStatusView })
        let overlayIndex = try #require(canvas.subviews.firstIndex { $0 === overlay })
        let recoveryIndex = try #require(canvas.subviews.firstIndex { $0 === recovery })
        #expect(recoveryIndex > overlayIndex, "Existing real recovery controls remain above the composer")
        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let field = try #require(composerFields(overlay).first)
        let window = try #require(controller.window)
        #expect(window.firstResponder === field && !window.isVisible)
        let project = try document.engine.projectJson()
        let manager = field.typingUndo; manager.groupsByEvent = false
        manager.beginUndoGrouping(); field.insertText("Unsent multiline", replacementRange: NSRange(location: 0, length: field.string.utf16.count)); field.breakUndoCoalescing(); manager.endUndoGrouping()
        let draft = field.string; field.setSelectedRange(NSRange(location: 7, length: 3))
        field.cancelOperation(nil)
        #expect(!controller.composerPresentation.isPresented && chat.composer == draft && !chat.busy)
        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let same = try #require(composerFields(overlay).first)
        #expect(same === field && window.firstResponder === field)
        #expect(field.selectedRange() == NSRange(location: 7, length: 3) && manager.canUndo)
        manager.undo()
        #expect(field.string.isEmpty && chat.composer.isEmpty)
        #expect(try document.engine.projectJson() == project && !document.isDocumentEdited)
        manager.groupsByEvent = true // Real key events group by event.
        field.keyDown(with: try composerKey(36, "\r", modifiers: [.shift], window: window))
        #expect(field.string.contains("\n") && chat.rows.isEmpty && !chat.busy)
        field.keyDown(with: try composerKey(36, "\r", modifiers: [.command], window: window))
        #expect(chat.rows.isEmpty && !chat.busy)
        // IME Return belongs to the native marked-text editor, not submission.
        field.setMarkedText("仮", selectedRange: NSRange(location: 1, length: 0), replacementRange: NSRange(location: 0, length: 0))
        field.keyDown(with: try composerKey(36, "\r", window: window))
        #expect(chat.rows.isEmpty && !chat.busy)
        field.unmarkText()
        #expect(!window.isVisible)
    }

    @Test func retainedNativeFieldCannotWriteIntoSameUUIDReplacement() async throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let defaults = try #require(UserDefaults(suiteName: "507-replaced-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let overlay = try #require(controller.canvas?.assistantOverlay)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let old = try #require(composerFields(overlay).first)
        let oldDelegate = try #require(old.delegate)
        try document.engine.loadProjectJson(json: try document.engine.projectJson()); document.changed()
        // The reload normalizes the project; the replacement's own JSON is the baseline.
        let saved = try document.engine.projectJson()
        document.chatModel.composer = "Replacement draft"
        old.string = "Old retained edit"
        oldDelegate.textDidChange?(Notification(name: NSText.didChangeNotification, object: old))
        #expect(document.chatModel.composer == "Replacement draft")
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let fresh = try #require(composerFields(overlay).first)
        #expect(fresh !== old && !fresh.typingUndo.canUndo)
        oldDelegate.textDidChange?(Notification(name: NSText.didChangeNotification, object: old))
        #expect(document.chatModel.composer == "Replacement draft" && !fresh.typingUndo.canUndo)
        #expect(try document.engine.projectJson() == saved)
        #expect(controller.window?.isVisible == false)
    }
}

@MainActor
func composerFields(_ view: NSView) -> [AgentComposerTextView] {
    (view as? AgentComposerTextView).map { [$0] } ?? view.subviews.flatMap(composerFields)
}

@MainActor
func composerKey(_ code: UInt16, _ characters: String, modifiers: NSEvent.ModifierFlags = [], window: NSWindow) throws -> NSEvent {
    try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0,
        windowNumber: window.windowNumber, context: nil, characters: characters, charactersIgnoringModifiers: characters,
        isARepeat: false, keyCode: code))
}

extension AgentComposerTests {
    @Test func markedNativeComposerEscapeKeepsItsPresentationAndCompactPanel() async throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let defaults = try #require(UserDefaults(suiteName: "507-marked-escape-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window), overlay = try #require(controller.canvas?.assistantOverlay)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout(); controller.toggleLayersSidebar(nil); controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let field = try #require(composerFields(overlay).first)
        #expect(window.firstResponder === field && controller.overlay == .layers)
        field.setMarkedText("仮", selectedRange: NSRange(location: 1, length: 0), replacementRange: NSRange(location: 0, length: 0))
        #expect(field.hasMarkedText())
        let project = try document.engine.projectJson(), revision = document.engine.revision()
        // The real NSTextInputClient handles Escape before its owning window.
        field.cancelOperation(nil)
        #expect(controller.composerPresentation.isPresented && controller.overlay == .layers)
        #expect(window.firstResponder === field && !document.chatModel.busy && !document.chatModel.stopping)
        #expect(document.chatModel.question == nil)
        #expect(document.engine.revision() == revision && !document.proposalModel.hasProposal)
        #expect(try document.engine.projectJson() == project)
        field.unmarkText()
        #expect(!window.isVisible)
    }
}

extension AgentComposerTests {
    /// #507 review: the overlay hit-tests superview (unflipped Metal canvas)
    /// points against SwiftUI frames with a top-left origin, and a composer
    /// re-shown after Escape keeps its clickable bounds.
    @Test func composerHitTestUsesCanvasCoordinatesAndSurvivesHideAndReshow() async throws {
        _ = NSApplication.shared
        let document = MapDocument(); defer { document.close() }
        let defaults = try #require(UserDefaults(suiteName: "507-hit-test-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window), overlay = try #require(controller.canvas?.assistantOverlay)
        let canvas = try #require(overlay.superview)
        window.setFrame(NSRect(x: 0, y: 0, width: 900, height: 600), display: false)
        controller.applyShellLayout()
        for _ in 0..<4 { window.contentView?.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        #expect(!canvas.isFlipped && overlay.isFlipped)
        #expect(!document.proposalModel.hasComparison && !document.proposalModel.hasCard)
        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        let composer = try #require(controller.composerPresentation.controlBounds.max { $0.maxY < $1.maxY })
        #expect(composer.maxY > overlay.bounds.midY, "the composer sits at the bottom of the canvas")
        let inOverlay = NSPoint(x: composer.midX, y: composer.midY)
        let inCanvas = canvas.convert(inOverlay, from: overlay)
        #expect(inCanvas.y < canvas.bounds.midY, "an unflipped canvas puts the bottom at small y")
        #expect(overlay.hitTest(inCanvas) != nil, "a click on the composer reaches it")
        let mirrored = NSPoint(x: inCanvas.x, y: canvas.bounds.height - inCanvas.y)
        #expect(overlay.hitTest(mirrored) == nil, "the mirrored top strip reaches the map")

        let field = try #require(composerFields(overlay).first)
        #expect(field.acceptsFirstResponder)
        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        field.cancelOperation(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        #expect(!controller.composerPresentation.isPresented)
        #expect(overlay.hitTest(inCanvas) == nil, "a hidden composer lets clicks through")
        #expect(!field.acceptsFirstResponder && !field.canBecomeKeyView, "the hidden field leaves the key-view loop")
        // AppKit returns true even when the target refuses (the window takes
        // first responder instead), so check the actual responder.
        window.makeFirstResponder(field)
        #expect(window.firstResponder !== field, "the hidden field refuses keyboard focus")

        controller.askAssistant(nil)
        for _ in 0..<4 { overlay.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
        #expect(controller.composerPresentation.isPresented && field.acceptsFirstResponder)
        #expect(window.firstResponder === field)
        #expect(overlay.hitTest(inCanvas) != nil, "the re-shown composer is clickable again")
        #expect(!window.isVisible)
    }
}
