// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct LayoutTypographyTests {
    @Test func inspectorFormatsOnlyTheSelectedGraphemesAndRefusesAReplacedDocument() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func step<T>(_ action: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try action()
        }
        let model = LayoutWorkspaceModel(document: document)
        let page = try #require(step { model.addPage(.a4, landscape: false) })
        let content = "🗺️ Northern Peaks"
        let spec: JSONValue = .object(["at_pt":.array([.integer(50),.integer(70)]), "content":.string(content),
                                       "font":.object(["family":.string("Georgia"),"size_pt":.integer(32)])])
        let added = try step {
            let added = try JSONValue.parse(document.engine.artAddText(pageId: page.id, specJson: spec.jsonText))
            _ = try document.engine.textStyleAdd(specJson: #"{"name":"Heading","kind":"character","size_pt":52,"weight":600}"#)
            document.consumeNativeHistory()
            return added
        }
        let id = try #require(added.objectValue?["node"]?.objectValue?["id"]?.stringValue)
        document.state.refresh(from: document.engine)
        model.setSelection([id])
        let original = document.engine.documentLifecycleControl()
        let draft = LayoutTextDraft(pageID: page.id, artID: id, owner: original, anchor: .zero, box: nil, content: content)
        model.textDraft = draft
        let selected = (content as NSString).range(of: "Peaks")
        model.updateText(draft, content: content, composing: false, selected: selected)
        let target = try #require(model.typographyTarget())
        #expect(target.record.excerpt == "Peaks")
        #expect(target.record.text.selection.range == [content.utf8.count-5, content.utf8.count])
        let library = try #require(model.typeLibrary())
        let inspector = LayoutTypographyInspector(model: model, target: target, library: library)
        #expect(step { inspector.set("size_pt", .number(60)) })
        #expect(!inspector.set("tracking_pt", .number(2)))
        func current() throws -> LayoutTypographyInspector {
            try LayoutTypographyInspector(model: model, target: #require(model.typographyTarget()), library: #require(model.typeLibrary()))
        }
        let next = try current()
        let heading = try #require(next.library.styles.first)
        step { next.apply(heading) }
        let styled = try current()
        #expect(styled.value("size_pt")?.doubleValue == 60)
        #expect(styled.value("weight")?.doubleValue == 600)
        #expect(styled.target.record.text.selection.overrides.contains("size_pt"))
        let editor = LayoutTitleTextView(frame: CGRect(x: 0, y: 0, width: 300, height: 80))
        editor.string = content
        editor.setSelectedRange(selected)
        editor.displayTypography(styled.target.record, scale: 0.5)
        #expect(editor.selectedRange() == selected)
        #expect((editor.textStorage?.attribute(.font, at: selected.location, effectiveRange: nil) as? NSFont)?.pointSize == 30)
        #expect((editor.textStorage?.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)?.pointSize == 16)
        #expect(step { styled.send(["action": .string("reset"), "property":.string("size_pt"), "range":styled.target.bytes], label: "Reset Size") })
        #expect(try current().value("size_pt")?.doubleValue == 52)
        let projection = try JSONValue.parse(document.engine.typographyInspect(artId: id, rangeJson: "[0,7]"))
        #expect(projection.objectValue?["text"]?.objectValue?["selection"]?.objectValue?["common"]?.objectValue?["size_pt"]?.doubleValue == 32)
        manager.undo()
        #expect(try current().value("size_pt")?.doubleValue == 60)
        let last = try current()
        let saved = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: saved)
        document.state.refresh(from: document.engine)
        #expect(!last.set("size_pt", .integer(8)))
        #expect(model.typographyTarget() == nil)
    }

    @Test func libraryCanApplyNewStyleToTheSameSelectionAfterAHostRefresh() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func step<T>(_ action: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try action()
        }
        let model = LayoutWorkspaceModel(document: document)
        let page = try #require(step { model.addPage(.a4, landscape: false) })
        let text = "Glacier / Northwest"
        let art = try step {
            let art = try JSONValue.parse(document.engine.artAddText(pageId: page.id,
                specJson: #"{"at_pt":[25,45],"content":"Glacier / Northwest","font":{"family":"Georgia","size_pt":18}}"#))
            document.consumeNativeHistory()
            return art
        }
        let id = try #require(art.objectValue?["node"]?.objectValue?["id"]?.stringValue)
        document.state.refresh(from: document.engine)
        model.setSelection([id])
        let owner = document.engine.documentLifecycleControl()
        let draft = LayoutTextDraft(pageID: page.id, artID: id, owner: owner, anchor: .zero, box: nil, content: text)
        model.textDraft = draft
        model.updateText(draft, content: text, composing: false, selected: NSRange(location: 0, length: text.utf16.count))
        let original = try #require(model.typographyTarget())
        let create: [String: JSONValue] = ["action": .string("add_style"),
            "spec": .object(["kind": .string("character"), "name": .string("Atlas section")])]
        #expect(step { model.applyType(create, label: "Create", revision: original.record.revision, owner: owner, selection: original) })
        // A sheet refreshes immediately after Create. A later History snapshot can refresh the
        // canvas again without changing the engine revision or selected byte range.
        let library = try #require(model.typeLibrary())
        let target = try #require(model.typographyTarget())
        let style = try #require(library.styles.first(where: { $0.style.name == "Atlas section" }))
        #expect(style.run_count == 0)
        let apply: [String: JSONValue] = ["action": .string("apply"), "art_id": .string(id),
                                          "style_id": .string(style.id), "range": target.bytes]
        document.state.refresh(from: document.engine)
        #expect(step { model.applyType(apply, label: "Apply", revision: library.revision, owner: owner, selection: target) })
        #expect(model.typeLibrary()?.styles.first?.run_count == 1)
        #expect(model.typographyTarget()?.record.text.selection.char_style == style.id)
        let current = try #require(model.typographyTarget())
        model.updateText(draft, content: text, composing: false, selected: NSRange(location: 0, length: 7))
        #expect(!model.applyType(apply, label: "Refuse changed range", revision: current.record.revision,
                                 owner: owner, selection: current))
    }

    @Test func editorEnclosesTheEntireStyledTitleAndPreservesAnAreaBoxWidth() {
        let canvas = CGSize(width: 1000, height: 700)
        let anchor = CGPoint(x: 70, y: 160)
        let drawn = CGRect(x: 70, y: 90, width: 420, height: 87)
        let point = LayoutTextOverlay.editorBounds(anchor: anchor, box: nil, drawn: drawn, font: 32, canvas: canvas)
        #expect(point.contains(drawn.insetBy(dx: -3, dy: -2)))
        let box = CGRect(x: 70, y: 160, width: 110, height: 90)
        #expect(LayoutTextOverlay.editorBounds(anchor: anchor, box: box, drawn: drawn, font: 32, canvas: canvas) == box)
    }

    @Test func inspectorShowsOnlySubstitutionsInSelectedCharacters() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document)
        let page = try #require(model.addPage(.a4, landscape: false))
        let content = "Northern Peaks"
        let added = try JSONValue.parse(document.engine.artAddText(pageId: page.id,
            specJson: #"{"at_pt":[50,70],"content":"Northern Peaks","font":{"family":"Helvetica","size_pt":24}}"#))
        let id = try #require(added.objectValue?["node"]?.objectValue?["id"]?.stringValue)
        _ = try document.engine.artTextSetRange(artId: id, rangeJson: "[9,14]",
            propsJson: #"{"font":"CartoDefinitelyMissingFamily"}"#)
        document.state.refresh(from: document.engine)
        model.setSelection([id])
        let draft = LayoutTextDraft(pageID: page.id, artID: id, owner: document.engine.documentLifecycleControl(),
                                    anchor: .zero, box: nil, content: content)
        model.textDraft = draft
        for (word, families) in [("Northern", [String]()), ("Peaks", ["CartoDefinitelyMissingFamily"]),
                                  (content, ["CartoDefinitelyMissingFamily"])] {
            model.updateText(draft, content: content, composing: false, selected: (content as NSString).range(of: word))
            let target = try #require(model.typographyTarget())
            #expect(target.record.text.selection.substitutions.map { $0.requested.family } == families)
        }
    }

    @Test func commitPrivateTypingPreservesItsUtf16SelectionForFormatting() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        let draft = LayoutTextDraft(pageID: page.id, owner: document.engine.documentLifecycleControl(), anchor: CGPoint(x: 70, y: 70), box: nil)
        model.textDraft = draft
        let content = "West 🗻 Peaks"
        let selected = (content as NSString).range(of: "Peaks")
        model.updateText(draft, content: content, composing: true, selected: selected)
        let before = document.engine.revision()
        model.commitForTypography()
        #expect(document.engine.revision() == before)
        #expect(model.textDraft === draft)
        model.updateText(draft, content: content, composing: false, selected: selected)
        manager.beginUndoGrouping()
        model.commitForTypography()
        manager.endUndoGrouping()
        let target = try #require(model.typographyTarget())
        #expect(target.fromEditor && target.record.excerpt == "Peaks")
        #expect(model.textDraft?.selectedUTF16 == selected)
    }

    @Test func mixedGraphemesAndMarkedTextCannotRetargetToWholeObject() throws {
        let document = MapDocument()
        defer { document.close() }
        let content = "Pe\u{301}aks"
        let draft = LayoutTextDraft(pageID: "page", artID: "art", owner: document.engine.documentLifecycleControl(),
                                    anchor: .zero, box: nil, content: content)
        #expect(draft.typographyBytes(NSRange(location: 1, length: 2)) == [1,4])
        #expect(draft.typographyBytes(NSRange(location: 2, length: 0)) == nil)
        #expect(draft.typographyBytes(NSRange(location: 3, length: 0)) == [4,4])
        draft.composing = true
        #expect(draft.typographyBytes(NSRange(location: 1, length: 2)) == nil)
    }
}
