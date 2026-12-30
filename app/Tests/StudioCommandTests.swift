// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct StudioCommandTests {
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
