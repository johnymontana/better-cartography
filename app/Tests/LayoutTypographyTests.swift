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

extension LayoutTypographyTests {
    @Test func multilingualBoxKeepsRangeAndCompositionWhileCorrectingOverset() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let manager = try #require(doc.undoManager)
        manager.groupsByEvent = false
        func step<T>(_ block: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try block()
        }
        let m = LayoutWorkspaceModel(document: doc)
        let page = try #require(step { m.addPage(.a4, landscape: false) })
        let spec = #"{"at_pt":[72,72],"content":"Vallée des Lacs · 山の道 · Δέλτα and the north fork","font":{"family":"Helvetica","size_pt":18},"frame":{"type":"area","w":140,"h":220,"inset":3}}"#
        let item = try step {
            let record = try doc.engine.artAddText(pageId: page.id, specJson: spec)
            doc.consumeNativeHistory()
            return try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8))
        }
        doc.state.refresh(from: doc.engine)
        m.setSelection([item.id])
        func current() throws -> LayoutTypographyInspector {
            try LayoutTypographyInspector(model: m, target: #require(m.typographyTarget()), library: #require(m.typeLibrary()))
        }
        let content = try #require(try current().target.record.text.node.kind["content"]?.stringValue)
        let range = (content as NSString).range(of: "山の道")
        let draft = LayoutTextDraft(pageID: page.id, artID: item.id, owner: doc.engine.documentLifecycleControl(),
                                    anchor: .zero, box: CGRect(x: 0, y: 0, width: 140, height: 220), content: content)
        m.textDraft = draft
        m.updateText(draft, content: content, composing: false, selected: range)
        let before = try current()
        #expect(!step { before.resizeBox("h", points: -1) })
        #expect(step { before.set("tracking_pt", .number(2)) })
        #expect(!step { before.resizeBox("h", points: 25) })
        let active = try current()
        #expect(step { active.resizeBox("h", points: 25) })
        let overflow = try current()
        #expect(overflow.target.record.text.layout.overset)
        #expect(overflow.target.record.excerpt == "山の道")
        #expect(overflow.target.framePoints("inset") == 3)
        m.updateText(draft, content: content, composing: true, selected: range)
        #expect(!step { overflow.fitBox() })
        #expect(m.textDraft === draft && draft.composing)
        m.updateText(draft, content: content, composing: false, selected: range)
        let ready = try current()
        #expect(step { ready.fitBox() })
        let fitted = try current()
        #expect(!fitted.target.record.text.layout.overset)
        #expect(fitted.target.framePoints("w") == 140)
        #expect(fitted.target.framePoints("inset") == 3)
        #expect(fitted.value("tracking_pt")?.doubleValue == 2)
        #expect(m.textDraft === draft && draft.selectedUTF16 == range)
        #expect(fitted.target.record.excerpt == "山の道")
        #expect(draft.box.map { Double($0.height) } == fitted.target.framePoints("h"))
        m.dismissText()
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let project = root.appendingPathComponent("Title.bcarto")
        try doc.engine.savePackage(path: project.path)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: project, ofType: "com.bettercartography.bcarto.project")
        func export(_ engine: Engine, _ filename: String) async throws -> Data {
            let url = root.appendingPathComponent(filename)
            let runner = PageExportRunner(engine: engine, documentName: "Title", directory: nil, preflight: {})
            runner.choices.format = .png
            runner.choices.pages = "1"
            runner.choices.dpi = 72
            runner.run(to: url)
            for _ in 0..<1000 where runner.isRunning { try await Task.sleep(for: .milliseconds(10)) }
            try #require(!runner.isRunning)
            return try Data(contentsOf: url)
        }
        let beforeExport = try await export(doc.engine, "before.png")
        let reopenedExport = try await export(reopened.engine, "reopened.png")
        #expect(!beforeExport.isEmpty && beforeExport == reopenedExport)
    }
}

extension LayoutTypographyTests {
    @Test func pathTypographyDescribesMissingGlyphsAndNeverWidensTheRange() throws {
        let doc = MapDocument()
        defer { doc.close() }
        let m = LayoutWorkspaceModel(document: doc)
        let page = try #require(m.addPage(.a4, landscape: false))
        let path = try doc.engine.artAddPath(pageId: page.id, specJson: ##"{"svg_d":"M40 32 L74 32","stroke":"#123456"}"##)
        let curve = try JSONDecoder().decode(LayoutArtItem.self, from: Data(path.utf8))
        let title = try doc.engine.artAddText(pageId: page.id, specJson: #"{"name":"Trail","at_pt":[40,60],"content":"Summit Trail","font":{"family":"Helvetica","size_pt":18}}"#)
        let text = try JSONDecoder().decode(LayoutArtItem.self, from: Data(title.utf8))
        #expect(try doc.engine.artTextSetFrame(artId: text.id, frameJson: #"{"type":"on_path","path":"\#(curve.id)"}"#))
        doc.consumeNativeHistory()
        doc.state.refresh(from: doc.engine)
        m.selectItems([text.id])
        let draft = LayoutTextDraft(pageID: page.id, artID: text.id, owner: doc.engine.documentLifecycleControl(),
                                    anchor: .zero, box: nil, content: "Summit Trail")
        m.textDraft = draft
        m.updateText(draft, content: draft.content, composing: false, selected: NSRange(location: 0, length: 6))
        let target = try #require(m.typographyTarget())
        let layout = target.record.text.layout
        #expect(layout.overset && layout.visible_glyph_count < layout.glyph_count)
        let inspector = LayoutTypographyInspector(model: m, target: target, library: try #require(m.typeLibrary()))
        let revision = doc.engine.revision()
        #expect(inspector.pathSelection)
        #expect(!inspector.set("weight", .integer(600)))
        #expect(!inspector.set("italic", .bool(true)))
        #expect(doc.engine.revision() == revision)
        #expect(m.typographyTarget()?.record.excerpt == "Summit")
    }
}
