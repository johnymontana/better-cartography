// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Layout › Export… (⌘E, #901): the page export sheet on the document
/// window while the Layout workspace shows pages. File › Export… (⇧⌘E)
/// opens it too while the layout is shown, and the map's export sheet
/// otherwise: the window controller precedes the document in the responder
/// chain, so it answers `exportMap(_:)` and validates it.
extension MapWindowController {
    /// Where File › Export… goes: the page export sheet while the Layout
    /// workspace is shown, the map's export sheet otherwise.
    enum FileExportRoute { case map, pages, unavailable }

    private var exportingPages: Bool {
        if let proof = studio.review { return proof.layoutAvailable && proof.pageID != nil }
        return isLayoutVisible
    }
    var fileExportRoute: FileExportRoute { targetsScene ? .unavailable : exportingPages ? .pages : .map }

    /// Enabled while the Layout workspace shows a document with pages.
    var canExportPages: Bool { exportingPages && layoutWorkspace?.model.pages.isEmpty == false }

    @IBAction func exportPages(_ sender: Any?) {
        guard canExportPages, let document = inspector?.document, window?.attachedSheet == nil else {
            NSSound.beep(); return
        }
        // The page fields register in the document's pending edits: an
        // unfinished one is never exported or dropped.
        if inspector?.hasPendingEdits == true { refuse("Layout"); return }
        let reviewed = studio.review?.check
        if reviewed?.review.owner.isClosed() == true || reviewed?.observationFailure != nil {
            refuse("stalePrint")
            return
        }
        if document.printInspections.isReading || reviewed?.review.loading == true ||
            reviewed?.acting == true || reviewed?.observing == true {
            refuse("checkingPrint")
            return
        }
        clearRefusal()
        do { try document.flushPendingDocumentEdits() }
        catch { document.presentError(error); return }
        guard let presenter = window?.contentViewController else { return }
        let runner = PageExportRunner(
            engine: document.engine,
            documentName: Self.exportName(of: document),
            directory: document.fileURL?.deletingLastPathComponent(), studio: reviewed,
            preflight: { [weak document] in
                guard let document, !document.windowControllers.isEmpty else {
                    throw EngineError.Failed(message: "The document was closed before export capture.")
                }
                try document.flushPendingDocumentEdits()
            })
        runner.review.document = document
        runner.formHeight = min(460, max(208, (window?.contentLayoutRect.height ?? 600) - 210))
        let sheet = NSHostingController(rootView: PageExportSheet(runner: runner))
        sheet.sizingOptions = .preferredContentSize
        runner.host = sheet
        presenter.presentAsSheet(sheet)
    }

    /// File › Export…: the pages while the layout is shown, the map
    /// otherwise (`MapDocument.exportMap`, unchanged).
    @IBAction func exportMap(_ sender: Any?) {
        switch fileExportRoute {
        case .unavailable: return
        case .pages: exportPages(sender)
        case .map: (inspector?.document ?? document as? MapDocument)?.exportMap(sender)
        }
    }

    /// File › Export…'s rule: pages in the layout, layers on the map (as
    /// `MapDocument.validateMenuItem`).
    var canExportMapOrPages: Bool {
        switch fileExportRoute {
        case .unavailable: return false
        case .pages: return canExportPages
        case .map: return (inspector?.document ?? document as? MapDocument)?.state.layers.isEmpty == false
        }
    }

    /// The document's name without the package extension.
    private static func exportName(of document: MapDocument) -> String {
        let name = document.displayName ?? "Map"
        return name.hasSuffix(".bcarto") ? String(name.dropLast(".bcarto".count)) : name
    }
}
