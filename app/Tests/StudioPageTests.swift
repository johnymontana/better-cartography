// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioPageTests {
    @Test func reopenTheSelectedSheetByIdentityAcrossOrderAndUnitChanges() throws {
        let id = "StudioPageTests." + UUID().uuidString
        let prefs = try #require(UserDefaults(suiteName: id))
        defer { prefs.removePersistentDomain(forName: id) }
        let parent = FileManager.default.temporaryDirectory.appending(path: id)
        try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: parent) }
        let doc = MapDocument()
        defer { doc.close() }
        let pages = LayoutWorkspaceModel(document: doc, defaults: prefs)
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func step<T>(_ body: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return body()
        }
        pages.isShown = true
        #expect(pages.pages.isEmpty)
        let first = try #require(step { pages.addPage(.a2, landscape: false) })
        let mm = LayoutUnits.pointsPerMillimetre
        let edited = step { pages.apply(.bleed(3 * mm), to: first.id, actionName: "Change Bleed") }
        #expect(edited)
        let margins = step { pages.apply(.margins(all: 10 * mm), to: first.id, actionName: "Set Margins") }
        #expect(margins)
        let second = try #require(step { pages.addPage(.letter, landscape: true) })
        let moved = step { pages.movePage(pages.pageDrag(first.id), to: 1) }
        #expect(moved)
        let revision = doc.engine.revision()
        pages.unit = .inches
        #expect(pages.selectedPage?.id == first.id)
        #expect(pages.pages.map(\.id) == [second.id, first.id])
        #expect(doc.engine.revision() == revision)
        let package = parent.appending(path: "Atlas.bcarto")
        try doc.engine.savePackage(path: package.path)
        pages.isShown = false
        #expect(doc.state.activePageID == nil)
        let other = MapDocument()
        defer { other.close() }
        try other.read(from: package, ofType: "com.bettercartography.bcarto.project")
        other.state.refresh(from: other.engine)
        let layout = LayoutWorkspaceModel(document: other, defaults: prefs)
        layout.isShown = true
        let chosen = try #require(layout.selectedPage)
        #expect(chosen.id == first.id)
        #expect(chosen.sizePt == LayoutPagePreset.a2.sizePt(landscape: false))
        #expect(chosen.bleedPt == 3 * mm)
        #expect(chosen.marginsPt == Array(repeating: 10 * mm, count: 4))
        #expect(layout.unit == .inches)
        #expect(other.state.activePageID == first.id)
    }

    @Test func compactPagesAndInspectorStayOnDrawingBoard() throws {
        _ = NSApplication.shared
        let id = "StudioPageTests." + UUID().uuidString
        let prefs = try #require(UserDefaults(suiteName: id))
        defer { prefs.removePersistentDomain(forName: id) }
        let doc = MapDocument()
        defer { doc.close() }
        let host = MapWindowController(document: doc, preferences: prefs)
        doc.addWindowController(host)
        let window = try #require(host.window)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        host.applyShellLayout()
        let revision = doc.engine.revision()
        host.showLayout()
        if host.overlay != nil { host.dismissOverlay() }
        let entered = host.switchStudio(to: .drawing)
        #expect(entered)
        host.toggleLayersSidebar(nil)
        #expect(host.studio.mode == .drawing && host.overlay == .layers)
        host.toggleInspector(nil)
        #expect(host.studio.mode == .drawing && host.overlay == .inspector)
        host.dismissOverlay()
        host.layoutPreferenceChanged(enabled: false)
        #expect(!host.isLayoutVisible && !host.isLayoutAvailable)
        #expect(doc.engine.revision() == revision)
        #expect(host.layoutWorkspace?.model.pages.isEmpty == true)

        host.layoutPreferenceChanged(enabled: true)
        host.showLayout()
        let layout = try #require(host.layoutWorkspace?.model)
        let undo = try #require(doc.undoManager)
        undo.beginUndoGrouping()
        let added = layout.addPage(.a2, landscape: false)
        undo.endUndoGrouping()
        let page = try #require(added)
        let afterAdd = doc.engine.revision()
        layout.guidesVisible = false
        #expect(!layout.beginGuide(at: CGPoint(x: 60, y: 2)))
        layout.guidesVisible = true
        #expect(layout.beginGuide(at: CGPoint(x: 60, y: 2)))
        layout.guideDrag = nil
        #expect(layout.chooseTool(.text))
        if host.overlay != nil { host.dismissOverlay() }
        #expect(host.switchStudio(to: .drawing))
        let geometry = try #require(layout.pageGeometry)
        layout.canvasMouseDown(at: geometry.viewPoint(CGPoint(x: 100, y: 100)), shift: false)
        layout.canvasMouseUp()
        let draft = try #require(layout.textDraft)
        layout.updateText(draft, content: "Atlas", composing: false, selected: NSRange(location: 5, length: 0))
        host.toggleInspector(nil)
        #expect(host.overlay == .inspector)
        #expect(layout.textDraft === draft && draft.content == "Atlas")
        #expect(draft.selectedUTF16 == NSRange(location: 5, length: 0))
        #expect(doc.engine.revision() == afterAdd)
        host.dismissOverlay()
        #expect(host.overlay == nil)
        #expect(!host.switchStudio(to: .workbench))
        layout.updateText(draft, content: "Atlas", composing: true, selected: draft.selectedUTF16)
        host.toggleInspector(nil)
        #expect(host.overlay == nil)
        layout.updateText(draft, content: "Atlas", composing: false, selected: draft.selectedUTF16)
        host.layoutPreferenceChanged(enabled: false)
        #expect(host.isLayoutVisible && host.isLayoutAvailable)
        #expect(layout.textDraft != nil)
        #expect(!host.switchStudio(to: .workbench))
        #expect(doc.engine.revision() == afterAdd)
        layout.dismissText()
        #expect(host.leaveLayout())
        #expect(!host.isLayoutAvailable && layout.selectedPage?.id == page.id)
        #expect(doc.engine.revision() == afterAdd)
    }
}
