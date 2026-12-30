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

    static func publishSVG(_ svgData: Data, to board: NSPasteboard) -> Bool {
        let item = NSPasteboardItem()
        let vector = ExportOptions.pasteboardSvg(String(decoding: svgData, as: UTF8.self))
        guard vector.hasPrefix("<svg"), item.setData(Data(vector.utf8), forType: svg),
              item.setString(vector, forType: .string) else { return false }
        board.clearContents()
        return board.writeObjects([item])
    }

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

    // A delayed parse or cut must never present or commit in another editor.
    func cancelArtworkExchange() {
        clipboardTask?.cancel()
        svgImportTask?.cancel()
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
    }

    /// Capture the selection and clipboard generation before rendering. A
    /// later Copy in another app or a replaced document wins the race.
    @discardableResult
    func copyArtwork(cut: Bool, to board: NSPasteboard = .general, svgOnly: Bool = false) -> Task<Bool, Never>? {
        guard !(svgOnly && cut), canCopyArtwork, let origin = gestureOrigin() else { return nil }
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
                if (cut || svgOnly) && (!clipboardReady || (cut && document.isLocked) || selectedPage?.id != origin.pageID
                            || selection.items.map(\.id) != ids || engine.revision() != revision) {
                    refuse("The selection changed. Select the artwork again and retry.")
                    return false
                }
                let published = svgOnly ? LayoutClipboard.publishSVG(svg, to: board)
                    : LayoutClipboard.publish(payload, svgData: svg, png: png, to: board)
                guard published else {
                    refuse(svgOnly ? "Couldn’t copy this artwork as SVG." :
                        "Couldn’t put editable artwork on the clipboard. Nothing was removed.")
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
                      review: (@MainActor (LayoutSVGReport) -> Bool)? = nil) -> Bool {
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
                let placement = inPlace ? "Paste in Place · SVG origin at the page origin." : "Paste · SVG origin at 12 pt from the top and left."
                return board.changeCount == generation && (review?(report) ?? report.review(placement: placement))
                    && board.changeCount == generation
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
        guard isLayoutVisible, studio.mode != .proof, let window, window.attachedSheet == nil,
              !(window.firstResponder is NSTextView) else { return nil }
        return layoutWorkspace?.model
    }

    // Resolve the command on this responder chain. A second window for
    // the same document can have a different active workspace.
    @objc(copyAsSVG:) func copyArtworkOrMapAsSVG(_ sender: Any?) {
        guard studio.mode != .proof, let window, window.attachedSheet == nil,
              !(window.firstResponder is NSTextView) else { return }
        if isLayoutVisible { clipboardModel?.copyArtwork(cut: false, svgOnly: true) }
        else if allowsCanvasTool { (document as? MapDocument)?.copyAsSVG(sender) }
    }

    @objc(copy:) func copyLayoutArtwork(_ sender: Any?) { clipboardModel?.copyArtwork(cut: false) }
    @objc(cut:) func cutLayoutArtwork(_ sender: Any?) { clipboardModel?.copyArtwork(cut: true) }
    @objc(paste:) func pasteLayoutArtwork(_ sender: Any?) { clipboardModel?.pasteArtwork(inPlace: false) }
    @IBAction func pasteArtworkInPlace(_ sender: Any?) { clipboardModel?.pasteArtwork(inPlace: true) }
}
