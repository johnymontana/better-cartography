// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct StudioCommandTests {
    @Test func layoutClipboardYieldsToTextAndProofWithoutReadingThePasteboard() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        let suite = "studio-paste-\(UUID())"
        let prefs = try #require(UserDefaults(suiteName: suite))
        defer { document.close(); prefs.removePersistentDomain(forName: suite) }
        let host = MapWindowController(document: document, preferences: prefs)
        document.addWindowController(host)
        let window = try #require(host.window)
        let layout = try #require(host.layoutWorkspace?.model)
        host.showLayout()
        if host.overlay != nil { host.dismissOverlay() }
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        let added = layout.addPage(.a4, landscape: true)
        manager.endUndoGrouping()
        _ = try #require(added)
        #expect(host.switchStudio(to: .drawing))
        host.toggleLayersSidebar(nil)
        #expect(host.overlay == .layers)
        host.showSymbols(nil)
        #expect(host.overlay == .inspector && layout.showSymbolLibrary)
        layout.showSymbolLibrary = false
        host.dismissOverlay()
        let paste = NSMenuItem(title: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        let vector = NSMenuItem(title: "Copy as SVG", action: #selector(MapDocument.copyAsSVG(_:)), keyEquivalent: "c")
        #expect(host.validateMenuItem(paste))
        #expect(!host.validateMenuItem(vector))
        let field = NSTextView(frame: NSRect(x: 0, y: 0, width: 160, height: 40))
        window.contentView?.addSubview(field)
        #expect(window.makeFirstResponder(field))
        #expect(host.clipboardModel == nil)
        #expect(!host.validateMenuItem(paste))
        #expect(window.makeFirstResponder(window))
        field.removeFromSuperview()
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let svg = #"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="20"><rect width="10" height="10"/></svg>"#
        #expect(board.setData(Data(svg.utf8), forType: LayoutClipboard.svg))
        var presented = false
        #expect(layout.pasteArtwork(inPlace: false, from: board) { _ in presented = true; return false })
        let pending = try #require(layout.svgImportTask)
        #expect(host.switchStudio(to: .proof))
        _ = await pending.value
        #expect(!presented)
        #expect(host.clipboardModel == nil)
        #expect(!host.validateMenuItem(paste))
    }

    @Test func proofAndSheetRejectActionsEvenIfSentDirectly() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        let suite = "studio-commands-\(UUID())"
        let prefs = try #require(UserDefaults(suiteName: suite))
        defer { document.close(); prefs.removePersistentDomain(forName: suite) }
        let controller = MapWindowController(document: document, preferences: prefs)
        document.addWindowController(controller)
        let canvas = try #require(controller.canvas)
        let window = try #require(controller.window)
        let labels = NSMenuItem(title: "Labels", action: #selector(MapWindowController.toggleLabels(_:)), keyEquivalent: "")
        #expect(controller.validateMenuItem(labels))
        #expect(controller.switchStudio(to: .proof))
        #expect(!controller.validateMenuItem(labels))
        controller.toggleLabels(nil)
        #expect(!canvas.labelsMode)
        #expect(controller.switchStudio(to: .workbench))
        window.setFrame(.init(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        controller.toggleInspector(nil)
        #expect(controller.overlay == .inspector)
        #expect(!canvas.validateMenuItem(labels))
        let view = try #require(canvas.view as? MapCanvasView)
        let before = canvas.extent
        view.onPan?(28, 20)
        view.onGestureEnd?()
        canvas.toggleLabels(nil)
        #expect(canvas.extent == before)
        #expect(!canvas.labelsMode)
        controller.toggleInspector(nil)
        #expect(canvas.validateMenuItem(labels))
        let sheet = NSWindow(contentRect: .init(x: 0, y: 0, width: 250, height: 100),
                             styleMask: [.titled], backing: .buffered, defer: false)
        window.beginSheet(sheet)
        defer { window.endSheet(sheet) }
        #expect(!controller.validateMenuItem(labels))
        controller.toggleLabels(nil)
        #expect(!canvas.labelsMode)
    }
}
