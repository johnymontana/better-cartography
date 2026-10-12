// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

@MainActor
private final class TerrainEditorHostingController: NSHostingController<TerrainSettingsSheet> {
    let editor: TerrainEditorController
    init(document: MapDocument, editor: TerrainEditorController) {
        self.editor = editor
        super.init(rootView: TerrainSettingsSheet(document: document, model: editor, close: {}))
        rootView = TerrainSettingsSheet(document: document, model: editor) { [weak self] in self?.dismiss(nil) }
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { return nil }
}

/// Keep the tool tied to its document without entering a modal session. The
/// parent close observer cancels drafts only after NSDocument has completed its
/// own save/discard preflight; it never silently accepts a draft on tool close.
@MainActor
private final class TerrainEditorPanelAnimator: NSObject, NSViewControllerPresentationAnimator, NSWindowDelegate {
    private weak var parent: NSWindow?
    private weak var controller: NSViewController?
    private var panel: NSPanel?
    private let editor: TerrainEditorController
    private var dismissing = false
    private var nativeClose = false

    init(parent: NSWindow, editor: TerrainEditorController) {
        self.parent = parent
        self.editor = editor
        super.init()
    }
    deinit { NotificationCenter.default.removeObserver(self) }

    func animatePresentation(of viewController: NSViewController, from fromViewController: NSViewController) {
        guard let parent else { editor.shutdown(); return }
        let window = DocumentToolPanel(contentRect: NSRect(x: 0, y: 0, width: 940, height: 760),
                             styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: true)
        window.documentWindow = parent
        window.title = "Terrain · \(editor.title)"
        window.isReleasedWhenClosed = false
        window.hidesOnDeactivate = false
        window.isFloatingPanel = false
        window.contentMinSize = NSSize(width: 850, height: 620)
        window.delegate = self
        window.contentViewController = viewController
        self.panel = window
        self.controller = viewController
        editor.activateWindow = { [weak window] in window?.makeKeyAndOrderFront(nil) }
        editor.restoreCompositionFocus = { [weak self, weak window] in
            guard let self, !self.dismissing, let window, self.panel === window,
                  let parent = self.parent, window.parent === parent,
                  parent.isVisible, window.isVisible else { return }
            window.restoreDocumentFocus()
        }
        // Keep the footer on the physical screen on smaller displays.
        if let visible = parent.screen?.visibleFrame {
            window.setFrame(NSRect(x: max(visible.minX, parent.frame.midX - window.frame.width / 2),
                                   y: max(visible.minY, parent.frame.midY - window.frame.height / 2),
                                   width: min(window.frame.width, visible.width),
                                   height: min(window.frame.height, visible.height)), display: false)
        }
        NotificationCenter.default.addObserver(self, selector: #selector(parentWillClose),
                                               name: NSWindow.willCloseNotification, object: parent)
        NotificationCenter.default.addObserver(self, selector: #selector(parentDidEndSheet),
                                               name: NSWindow.didEndSheetNotification, object: parent)
        parent.addChildWindow(window, ordered: .above)
        window.makeKeyAndOrderFront(nil)
    }

    func animateDismissal(of viewController: NSViewController, from fromViewController: NSViewController) {
        dismissing = true
        editor.shutdown()
        editor.activateWindow = nil
        editor.restoreCompositionFocus = nil
        NotificationCenter.default.removeObserver(self)
        controller = nil
        guard let panel else { return }
        self.panel = nil
        panel.delegate = nil
        panel.parent?.removeChildWindow(panel)
        panel.orderOut(nil)
        if !nativeClose { panel.close() }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        // Red close is the same accepting path as Done. Invalid text keeps its
        // window/focus; Escape/Cancel Edit is the explicit discard path.
        if editor.flush() { dismiss() }
        return false
    }
    func windowWillClose(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === panel else { return }
        nativeClose = true
        dismiss()
    }
    @objc private func parentWillClose(_ notification: Notification) { dismiss() }
    @objc private func parentDidEndSheet(_ notification: Notification) {
        // Duplicate/Quit may report a rejected draft on the map's window after
        // the editor's initial focus request. Keep queued sheets in front; only
        // the unchanged invalid draft can request its tool back, once.
        guard !dismissing, let parent, parent.attachedSheet == nil else { return }
        editor.restoreInvalidDraftFocusAfterSheet()
    }
    private func dismiss() {
        guard !dismissing else { return }
        dismissing = true
        editor.shutdown()
        controller?.dismiss(nil)
    }
}

extension MapDocument {
    func showTerrainSettings(layerID: String) {
        guard let parent = windowForSheet, let presenter = parent.contentViewController else { return }
        if let existing = (presenter.presentedViewControllers ?? []).first(where: { $0 is TerrainEditorHostingController }) {
            existing.view.window?.makeKeyAndOrderFront(nil)
            return
        }
        let editor = TerrainEditorController(document: self, layerID: layerID)
        let controller = TerrainEditorHostingController(document: self, editor: editor)
        presenter.present(controller, animator: TerrainEditorPanelAnimator(parent: parent, editor: editor))
    }
}
