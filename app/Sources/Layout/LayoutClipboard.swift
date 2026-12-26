// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers

/// One pasteboard item, in preference order. Only explicit Edit actions
/// inspect its bytes. The engine's agent operations never read NSPasteboard.
@MainActor
enum LayoutClipboard {
    static let artwork = NSPasteboard.PasteboardType("com.bettercartography.art")
    static let svg = NSPasteboard.PasteboardType(UTType.svg.identifier)

    static func publish(_ payload: String, svgData: Data, png: Data, to board: NSPasteboard) -> Bool {
        let item = NSPasteboardItem()
        let data = Data(payload.utf8)
        let vector = ExportOptions.pasteboardSvg(String(decoding: svgData, as: UTF8.self))
        guard item.setData(data, forType: artwork),
              item.setData(Data(vector.utf8), forType: svg),
              item.setData(png, forType: .png) else { return false }
        board.clearContents()
        guard board.writeObjects([item]) else { return false }
        // A successful write must make the editable copy readable before
        // Cut is allowed to remove the originals.
        return board.data(forType: artwork) == data
    }
}

extension LayoutWorkspaceModel {
    var artworkInsertionReady: Bool {
        selectedPage != nil && drag == nil && nodeDrag == nil && guideDrag == nil
            && shapeDrag == nil && penDraft == nil && textDraft == nil && !typographyDraftPending
            && crop == nil && frameContents == nil && frameAnchorEditor == nil && artworkDialog == nil
    }

    private var clipboardReady: Bool { artworkInsertionReady && svgImportTask == nil }

    var canCopyArtwork: Bool {
        clipboardReady && clipboardTask == nil && !selection.isEmpty
    }

    var canCutArtwork: Bool {
        canCopyArtwork && !document.isLocked && selection.items.allSatisfy { !$0.locked }
    }

    var canPasteArtwork: Bool {
        clipboardReady && clipboardTask == nil && !document.isLocked
            && NSPasteboard.general.availableType(from: [LayoutClipboard.artwork, LayoutClipboard.svg]) != nil
    }

    /// Capture the selection and clipboard generation before rendering. A
    /// later Copy in another app or a replaced document wins the race.
    @discardableResult
    func copyArtwork(cut: Bool, to board: NSPasteboard = .general) -> Task<Bool, Never>? {
        guard canCopyArtwork, let origin = gestureOrigin() else { return nil }
        guard !cut || canCutArtwork else {
            refuse("Unlock the document and selected artwork before cutting.")
            return nil
        }
        let ids = selection.items.map(\.id)
        let incarnation = origin.history.incarnationId()
        let revision = origin.revision
        let generation = board.changeCount
        let task = Task { [weak self, engine = document.engine] in
            defer { self?.clipboardTask = nil }
            do {
                let (payload, svg, png, warnings) = try await Task.detached(priority: .userInitiated) {
                    let copy = try engine.artClipboardCopy(incarnation: incarnation, revision: revision, artIds: ids, cut: cut)
                    return (copy.payload, Data(copy.svg), Data(copy.png), copy.warnings)
                }.value
                guard let self, !Task.isCancelled, !origin.history.isClosed(),
                      engine.documentLifecycleControl().incarnationId() == incarnation else { return false }
                guard board.changeCount == generation else {
                    refuse("The clipboard changed while preparing the artwork. Copy again.")
                    return false
                }
                if cut && (!clipboardReady || document.isLocked || selectedPage?.id != origin.pageID
                            || selection.items.map(\.id) != ids || engine.revision() != revision) {
                    refuse("The selection changed. Select the artwork again before cutting.")
                    return false
                }
                guard LayoutClipboard.publish(payload, svgData: svg, png: png, to: board) else {
                    refuse("Couldn’t put editable artwork on the clipboard. Nothing was removed.")
                    return false
                }
                if cut {
                    guard document.performScopedEngineEdit("Cut Artwork", expectedHistory: origin.history, onError: fail,
                        { engine, admission in try engine.artClipboardCut(admission: admission, payload: payload) })
                    else { return false }
                    selectItems([])
                }
                if let warning = warnings.first { refuse("Copied. " + warning) }
                else { clearError() }
                return true
            } catch {
                self?.fail(error)
                return false
            }
        }
        clipboardTask = task
        return task
    }

    @discardableResult
    func pasteArtwork(inPlace: Bool, from board: NSPasteboard = .general,
                      review: @escaping @MainActor (LayoutSVGReport) -> Bool = { $0.review() }) -> Bool {
        guard clipboardReady, clipboardTask == nil, !document.isLocked, let origin = gestureOrigin() else { return false }
        let generation = board.changeCount
        // Never fall back to an approximation when editable data is
        // present but stale or corrupt. External SVG needs explicit review.
        if board.availableType(from: [LayoutClipboard.artwork]) == nil {
            guard let svg = board.data(forType: LayoutClipboard.svg), svg.count <= 16 * 1024 * 1024,
                  board.changeCount == generation else {
                refuse("Copy editable artwork or an SVG of at most 16 MiB before pasting.")
                return false
            }
            return reviewSVG(.clipboard(svg, inPlace: inPlace), origin: origin) { report in
                board.changeCount == generation && review(report) && board.changeCount == generation
            } != nil
        }
        guard let data = board.data(forType: LayoutClipboard.artwork), data.count <= 16 * 1024 * 1024,
              board.changeCount == generation, let payload = String(data: data, encoding: .utf8) else {
            refuse("Copy the artwork again before pasting.")
            return false
        }
        guard clipboardReady, clipboardTask == nil, !document.isLocked, selectedPage?.id == origin.pageID else { return false }
        var pasted: [String] = []
        let changed = document.performScopedEngineEdit(inPlace ? "Paste in Place" : "Paste Artwork",
            expectedHistory: origin.history, onError: fail) { engine, admission in
            pasted = try engine.artClipboardPaste(admission: admission, incarnation: origin.history.incarnationId(),
                revision: origin.revision, pageId: origin.pageID, payload: payload, inPlace: inPlace)
            return !pasted.isEmpty
        }
        if changed {
            clearError()
            isolatedGroupID = nil
            selectItems(pasted)
            focusPageCanvas?()
        }
        return changed
    }
}

/// Use the responder chain for ordinary Cut/Copy/Paste. Text editors and
/// their field editors handle their own shortcuts before the window.
extension MapWindowController {
    var clipboardModel: LayoutWorkspaceModel? {
        guard isLayoutVisible, window?.attachedSheet == nil, !(window?.firstResponder is NSTextView) else { return nil }
        return layoutWorkspace?.model
    }

    @objc(copy:) func copyLayoutArtwork(_ sender: Any?) { clipboardModel?.copyArtwork(cut: false) }
    @objc(cut:) func cutLayoutArtwork(_ sender: Any?) { clipboardModel?.copyArtwork(cut: true) }
    @objc(paste:) func pasteLayoutArtwork(_ sender: Any?) { clipboardModel?.pasteArtwork(inPlace: false) }
    @IBAction func pasteArtworkInPlace(_ sender: Any?) { clipboardModel?.pasteArtwork(inPlace: true) }
}
