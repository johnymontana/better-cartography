// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct AgentComposerTests {
    @Test func presentationFocusAndHideDoNotChangeDocumentOrHostSelection() throws {
        let engine = Engine()
        let state = DocumentState(); state.refresh(from: engine)
        let before = try engine.projectJson()
        let presentation = AgentComposerPresentation()
        #expect(presentation.isPresented && presentation.focusRequest == 0)
        presentation.showAndFocus()
        #expect(presentation.isPresented && presentation.focusRequest == 1)
        presentation.hide()
        #expect(!presentation.isPresented)
        presentation.showAndFocus()
        #expect(presentation.focusRequest == 2)
        #expect(try engine.projectJson() == before)
        #expect(engine.hostContextJson() == nil)
    }

    @Test func captureIsImmutableNativeInputAndNeverPublishesByItself() throws {
        let (engine, state, first, second, directory) = try fixture()
        defer { try? FileManager.default.removeItem(at: directory) }
        state.selectedLayerIDs = [first]
        state.selectedFeatureLayerID = first; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: first, featureID: 0)
        let before = try engine.projectJson()
        let captured = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
                                                              lifecycle: engine.documentLifecycleControl())
        state.selectedLayerIDs = [second]
        state.selectedFeatureLayerID = second; state.selectedFeatureIDs = []
        state.selectedLabel = nil
        #expect(captured.selectedLayerIDs == [first])
        #expect(captured.selectedFeatureIDs == [.init(layerID: first, featureID: 0)])
        #expect(captured.selectedLabelIDs == [.init(layerID: first, featureID: 0)])
        #expect(captured.title.contains("First"))
        #expect(engine.hostContextJson() == nil && engine.revision() == UInt64(state.revision))
        #expect(try engine.projectJson() == before)
        let excluded = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                              lifecycle: engine.documentLifecycleControl())
        #expect(excluded.selectedLayerIDs.isEmpty && excluded.selectedFeatureIDs.isEmpty && excluded.selectedLabelIDs.isEmpty)
        #expect(excluded.requestID != captured.requestID)
        #expect(state.selectedLayerIDs == [second])
        #expect(engine.hostContextJson() == nil)
    }

    @Test func proposalTargetsUseOnlyOriginalIDsAndRejectAmbiguousInput() throws {
        let (engine, state, first, second, directory) = try fixture()
        defer { try? FileManager.default.removeItem(at: directory) }
        state.selectedLayerIDs = [second]
        state.selectedFeatureLayerID = second; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: second, featureID: 0)
        let context = try AgentChatSubmissionContext.capture(source: .proposalTargets([first]), state: state,
                                                             lifecycle: engine.documentLifecycleControl())
        #expect(context.selectedLayerIDs == [first])
        #expect(context.selectedFeatureIDs.isEmpty && context.selectedLabelIDs.isEmpty)
        #expect(context.documentID == engine.documentId())
        for targets in [[], [first, first], [""]] {
            do {
                _ = try AgentChatSubmissionContext.capture(source: .proposalTargets(targets), state: state,
                                                           lifecycle: engine.documentLifecycleControl())
                Issue.record("Ambiguous original targets must not become the current selection")
            } catch { }
        }
        #expect(state.selectedLayerIDs == [second] && engine.hostContextJson() == nil)
    }

    private func fixture() throws -> (Engine, DocumentState, String, String, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent("point.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: file)
        let engine = Engine()
        let first = try engine.importVector(path: file.path, name: "First")
        let second = try engine.importVector(path: file.path, name: "Second")
        let state = DocumentState(); state.refresh(from: engine)
        return (engine, state, first.id, second.id, directory)
    }
}

extension AgentComposerTests {
    @Test func sendCapturesBeforeClearAndCaptureFailureKeepsTheDraft() async throws {
        let backend = ChatPresentationBackend(); let chat = AgentChatModel(backend: backend)
        chat.composer = "My original draft"
        backend.onCapture = { #expect(chat.composer == "My original draft" && !chat.busy) }
        chat.submitComposer()
        let captured = try #require(chat.activeSubmissionContext)
        #expect(chat.composer.isEmpty && chat.busy && backend.capturedContexts == [captured])
        for _ in 0..<1_000 where chat.busy { await Task.yield() }
        #expect(chat.activeSubmissionContext == nil && backend.releasedContexts == [captured])
        chat.composer = "Keep this on capture failure"
        backend.captureError = CancellationError()
        chat.send()
        #expect(chat.composer == "Keep this on capture failure" && !chat.busy)
        #expect(backend.capturedContexts.count == 1)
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
        field.keyDown(with: try composerKey(36, "\r", modifiers: [.shift], window: window))
        #expect(field.string.contains("\n") && backend.capturedContexts.isEmpty)
        field.keyDown(with: try composerKey(36, "\r", modifiers: [.command], window: window))
        #expect(backend.capturedContexts.isEmpty && !chat.busy)
        // IME Return belongs to the native marked-text editor, not submission.
        field.setMarkedText("仮", selectedRange: NSRange(location: 1, length: 0), replacementRange: NSRange(location: 0, length: 0))
        let before = backend.capturedContexts.count
        field.keyDown(with: try composerKey(36, "\r", window: window))
        #expect(backend.capturedContexts.count == before && !chat.busy)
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
        let saved = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: saved); document.changed()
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
        #expect(document.chatModel.activeSubmissionContext == nil && document.chatModel.question == nil)
        #expect(document.engine.revision() == revision && !document.proposalModel.hasProposal)
        #expect(try document.engine.projectJson() == project)
        field.unmarkText()
        #expect(!window.isVisible)
    }
}
