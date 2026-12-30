// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct LayoutTextToolTests {
    @MainActor private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let geometry: LayoutPageGeometry

        func step<T>(_ body: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try body()
        }
        func start(dragTo: CGPoint? = nil) throws -> LayoutTextDraft {
            model.canvasMouseDown(at: geometry.viewPoint(CGPoint(x: 100, y: 100)), shift: false)
            if let dragTo { model.canvasMouseDragged(to: geometry.viewPoint(dragTo), shift: false) }
            model.canvasMouseUp()
            return try #require(model.textDraft)
        }
        func kind(_ id: String) throws -> [String: Any] {
            let data = Data(try document.engine.artTextGet(artId: id).utf8)
            let record = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            let node = try #require(record["node"] as? [String: Any])
            return try #require(node["kind"] as? [String: Any])
        }
    }

    private func fixture() throws -> Fixture {
        let doc = MapDocument()
        let manager = try #require(doc.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: doc)
        manager.beginUndoGrouping()
        _ = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        #expect(model.chooseTool(.text))
        return try Fixture(document: doc, model: model, manager: manager, geometry: #require(model.pageGeometry))
    }

    @Test func askSeesCommittedTextRangeAndCannotFlushPendingPageText() throws {
        let f = try fixture()
        defer { f.document.close() }
        f.model.isShown = true
        let draft = try f.start()
        let range = NSRange(location: 0, length: 4)
        f.model.updateText(draft, content: "West Fork", composing: false, selected: range)
        #expect(f.step { f.model.finishTextEditing() })
        let item = try #require(f.model.selection.items.first)
        let point = f.geometry.viewPoint(CGPoint(x: item.bounds.midX, y: item.bounds.midY))
        #expect(f.model.editText(at: point))
        let edit = try #require(f.model.textDraft)
        f.model.updateText(edit, content: "West Fork", composing: false, selected: range)
        let selection = StudioAskSubject(document: f.document, layout: f.model)
        #expect(selection.payload.selectedTextRange?.end == 4 && selection.title.contains("4 selected"))
        let before = f.document.engine.revision()
        f.model.updateText(edit, content: "East Fork", composing: false, selected: range)
        let subject = StudioAskSubject(document: f.document, layout: f.model)
        #expect(subject.matches(f.document))
        let backend = NativeAgentChatBackend.product(document: f.document)
        #expect(throws: (any Error).self) { try backend.validateForAsk(subject, tracking: subject.boundary()) }
        #expect(f.document.engine.revision() == before && f.model.textDraft === edit)
        #expect(edit.content == "East Fork" && edit.selectedUTF16 == range && f.document.hasRegisteredDrafts)
    }

    @Test func replacingDocumentBetweenPressAndReleaseCancelsTextGesture() throws {
        let f = try fixture()
        defer { f.document.close() }
        let json = try f.document.engine.projectJson()
        f.model.textDown(at: f.geometry.viewPoint(CGPoint(x: 100, y: 100)))
        #expect(f.model.textPress != nil)
        try f.document.engine.loadProjectJson(json: json)
        let reopened = try f.document.engine.projectJson()
        f.model.textUp()
        #expect(f.model.textDraft == nil)
        #expect(try f.document.engine.projectJson() == reopened)
    }

    @Test func textEditorOwnsMenuUndoEvenWhenItsHistoryIsEmpty() throws {
        _ = NSApplication.shared
        let editor = LayoutTitleTextView(frame: NSRect(x: 0, y: 0, width: 200, height: 40))
        editor.allowsUndo = true
        editor.string = "Vallée"
        let undo = NSMenuItem(title: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        let redo = NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        let undoAction = try #require(undo.action)
        let redoAction = try #require(redo.action)
        try #require(editor.responds(to: undoAction))
        try #require(editor.responds(to: redoAction))
        #expect(!editor.validateMenuItem(undo))
        let manager = try #require(editor.undoManager)
        manager.beginUndoGrouping()
        editor.insertText("Été", replacementRange: NSRange(location: 0, length: 6))
        manager.endUndoGrouping()
        #expect(editor.validateMenuItem(undo))
        #expect(NSApp.sendAction(undoAction, to: editor, from: undo))
        #expect(editor.string == "Vallée")
        #expect(!editor.validateMenuItem(undo))
        #expect(editor.validateMenuItem(redo))
        #expect(NSApp.sendAction(redoAction, to: editor, from: redo))
        #expect(editor.string == "Été")
    }

    @Test func pointTitleAndDoubleClickEditAreEachOneUndoStep() throws {
        let f = try fixture()
        defer { f.document.close() }
        let revision = f.document.engine.revision()
        let title = try f.start()
        let caret = NSRange(location: 0, length: 0)
        f.model.updateText(title, content: "Larkspur", composing: false, selected: caret)
        f.model.updateText(title, content: "Larkspur Range", composing: false, selected: caret)
        #expect(f.document.engine.revision() == revision)
        #expect(f.step { f.model.canvasEscape() })
        let item = try #require(f.model.selection.items.first)
        #expect(try f.kind(item.id)["content"] as? String == "Larkspur Range")
        #expect(f.model.chooseTool(.select))
        #expect(f.model.canvasDoubleClick(at: f.geometry.viewPoint(CGPoint(x: item.bounds.midX, y: item.bounds.midY))))
        let edit = try #require(f.model.textDraft)
        #expect(edit.box == nil)
        let range = (edit.content as NSString).range(of: "Range")
        f.model.updateText(edit, content: edit.content, composing: false, selected: range)
        #expect(f.document.state.selectedTextRange == .init(artID: item.id, start: 9, end: 14))
        f.model.updateText(edit, content: "Larkspur Peaks", composing: false, selected: caret)
        #expect(f.document.state.selectedTextRange == nil)
        try f.step { try f.document.flushPendingDocumentEdits() }
        #expect(try f.kind(item.id)["content"] as? String == "Larkspur Peaks")
        f.manager.undo()
        #expect(try f.kind(item.id)["content"] as? String == "Larkspur Range")
        f.manager.undo()
        #expect(f.model.pageItems.isEmpty)
        f.manager.redo()
        f.manager.redo()
        #expect(try f.kind(item.id)["content"] as? String == "Larkspur Peaks")
    }

    @Test func unchangedTitleContinuesEditingOnlyAcrossASharedHistoryFork() throws {
        let f = try fixture()
        defer { f.document.close() }
        let title = try f.start()
        let caret = NSRange(location: 0, length: 0)
        f.model.updateText(title, content: "Before", composing: false, selected: caret)
        #expect(f.step { f.model.canvasEscape() })
        let item = try #require(f.model.selection.items.first)
        #expect(f.model.chooseTool(.select))
        #expect(f.model.canvasDoubleClick(at: f.geometry.viewPoint(CGPoint(x: item.bounds.midX, y: item.bounds.midY))))
        let edit = try #require(f.model.textDraft)
        #expect(!edit.changed && !f.document.hasRegisteredDrafts)
        let copy = try f.document.engine.preparePackageWrite().withNewDocumentIdentity()
        #expect(f.document.engine.adoptDocumentIdentity(contents: copy))
        f.model.updateText(edit, content: "After", composing: false, selected: caret)
        try f.step { try f.document.flushPendingDocumentEdits() }
        #expect(try f.kind(item.id)["content"] as? String == "After")
    }

    @Test func areaCompositionRefusesSaveUntilAcceptedAndOneCommandRetainsFrame() async throws {
        let f = try fixture()
        defer { f.document.close() }
        let draft = try f.start(dragTo: CGPoint(x: 25, y: 40))
        let editor = LayoutTitleTextView(frame: CGRect(x: 0, y: 0, width: 200, height: 80))
        editor.compositionChanged = { view in
            f.model.updateText(draft, content: view.string, composing: view.hasMarkedText(), selected: view.selectedRange())
        }
        let selection = NSRange(location: 0, length: 1)
        let current = NSRange(location: NSNotFound, length: 0)
        editor.setMarkedText("や", selectedRange: selection, replacementRange: current)
        #expect(editor.hasMarkedText())
        #expect(throws: (any Error).self) { try f.document.flushPendingDocumentEdits() }
        #expect(f.model.pageItems.isEmpty)
        editor.cancelOperation(nil)
        #expect(!editor.hasMarkedText() && editor.string.isEmpty)
        #expect(!f.document.inspectorEdits.hasPendingEdits)
        editor.setMarkedText("やま", selectedRange: selection, replacementRange: current)
        editor.insertText("山", replacementRange: current)
        #expect(!editor.hasMarkedText() && draft.content == "山")
        try f.step { try f.document.flushPendingDocumentEdits() }
        let item = try #require(f.model.selection.items.first)
        let kind = try f.kind(item.id)
        #expect(kind["content"] as? String == "山")
        let frame = try #require(kind["frame"] as? [String: Any])
        #expect(frame["type"] as? String == "area")
        #expect(frame["w"] as? Double == 75 && frame["h"] as? Double == 60)
        f.manager.undo()
        // The engine change is immediate. The window consumes the history
        // receipt before its page cache reflects the completed Undo.
        #expect(try f.document.engine.artList(pageId: draft.pageID) == "[]")
        try await f.document.synchronizeAgentContext()
        #expect(f.model.pageItems.isEmpty)
    }

    @Test func pointTextOnlyWrapsAtExplicitBreaksAndAreaUsesActualWidthAtZoom() throws {
        let view = LayoutTitleTextView(frame: CGRect(x: 0, y: 0, width: 250, height: 48))
        let container = try #require(view.textContainer)
        for zoom: CGFloat in [0.5, 1.0, 2.0] {
            view.configureWrapping(box: nil, inset: 0, zoom: zoom)
            #expect(!container.widthTracksTextView && view.isHorizontallyResizable)
            #expect(container.containerSize.width > 10_000_000)
            view.configureWrapping(box: CGRect(x: 20, y: 20, width: 35, height: 75), inset: 2, zoom: zoom)
            #expect(!container.widthTracksTextView && !view.isHorizontallyResizable)
            #expect(abs(container.containerSize.width - 31 * zoom) < 0.000001)
            #expect(container.lineFragmentPadding == 0 && view.textContainerInset.width == 2 * zoom)
        }
    }

    @Test func refusedDraftKeepsKeyboardDeletionInItsTextView() throws {
        let f = try fixture()
        defer { f.document.close() }
        let draft = try f.start()
        f.model.updateText(draft, content: "original", composing: false, selected: NSRange(location: 0, length: 0))
        #expect(f.step { f.model.finishTextEditing() })
        let item = try #require(f.model.selection.items.first)
        let point = f.geometry.viewPoint(CGPoint(x: item.bounds.midX, y: item.bounds.midY))
        #expect(f.model.editText(at: point))
        let edit = try #require(f.model.textDraft)
        // Empty content on an existing node is refused by the engine.
        f.model.updateText(edit, content: "", composing: false, selected: NSRange(location: 0, length: 0))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200),
                              styleMask: .borderless, backing: .buffered, defer: false)
        let board = LayoutPasteboardView(frame: window.frame, device: nil)
        window.contentView = board
        let field = NSTextView(frame: NSRect(x: 0, y: 0, width: 150, height: 32))
        board.addSubview(field)
        field.string = "repair"
        field.setSelectedRange(NSRange(location: 0, length: 6))
        #expect(window.makeFirstResponder(field))
        board.admitPointer = { f.model.finishTextEditing() }
        let event = try #require(NSEvent.mouseEvent(with: .leftMouseDown, location: .zero, modifierFlags: [],
                                                    timestamp: 0, windowNumber: window.windowNumber,
                                                    context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
        board.mouseDown(with: event)
        #expect(window.firstResponder === field)
        window.firstResponder?.deleteBackward(nil)
        #expect(field.string.isEmpty)
        #expect(try f.kind(item.id)["content"] as? String == "original")
        #expect(f.model.textDraft === edit)
    }

    @Test func nativeSelectionsTranslateWholeGraphemesToEngineScalarRanges() {
        let doc = MapDocument()
        defer { doc.close() }
        let content = "e\u{301}🧑🏽‍🌾山"
        let draft = LayoutTextDraft(pageID: "p", artID: "t", owner: doc.engine.documentLifecycleControl(), anchor: .zero, box: nil, content: content)
        let emoji = (content as NSString).range(of: "🧑🏽‍🌾")
        #expect(draft.selection(emoji) == .init(artID: "t", start: 2, end: 6))
        #expect(draft.selection(NSRange(location: 0, length: 1)) == nil)
        #expect(draft.selection(NSRange(location: emoji.location + 1, length: 1)) == nil)
        draft.content += "!"
        #expect(draft.selection(emoji) == nil)
    }
}
