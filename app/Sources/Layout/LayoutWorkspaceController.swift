// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// The Layout workspace of one map window (#841, board 18): the pages in
/// the sidebar, the selected page on the pasteboard in the center and the
/// page inspector. Like the Catalog's, its three hosting controllers live as
/// long as the window, so switching workspaces keeps the selected page, the
/// unit and any field being typed in.
@MainActor
final class LayoutWorkspaceController {
    let model: LayoutWorkspaceModel
    let pages: NSViewController
    let center: NSViewController
    let inspector: NSViewController
    /// Whether the inspector (the page inspector) is requested while the
    /// layout is shown; `nil` elsewhere. Never saved in MapShellPreferences.
    var inspectorRequest: Bool?
    /// The layout opened the compact inspector overlay and closes it again.
    var openedInspectorOverlay = false
    /// Settings withdrew the workspace while a page field was unfinished:
    /// the tab goes as soon as the window leaves the layout.
    var withdrawalPending = false

    init(document: MapDocument, defaults: UserDefaults = .standard) {
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        self.model = model
        pages = NSHostingController(rootView: LayoutPagesSidebar(model: model)
            .environment(\.pendingDocumentEdits, document.pendingEdits))
        center = NSHostingController(rootView: LayoutPageCanvas(model: model)
            .environment(\.pendingDocumentEdits, document.pendingEdits))
        inspector = NSHostingController(rootView: LayoutInspectorTabs(model: model)
            .environment(\.pendingDocumentEdits, document.pendingEdits))
        for controller in [pages, center, inspector] { controller.view.setAccessibilityElement(false) }
    }

    /// The workspace is being shown: its page becomes the active page the
    /// assistant's context names (#911).
    func activate() {
        model.clearError()
        model.document.proof.show(in: model.document.windowForSheet)
        model.isShown = true
    }

    /// Leaving the workspace: nothing to stop; the page state is the
    /// engine's. No page is active elsewhere (#911).
    func deactivate() {
        model.document.proof.hide()
        model.cancelArtworkExchange()
        model.isShown = false
    }
}
