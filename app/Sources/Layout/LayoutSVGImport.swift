// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers

/// A compatibility report for the selected file. The text view is plain
/// text. Reading the report never opens an external image or hyperlink.
struct LayoutSVGReport: Decodable, Sendable {
    struct Entry: Decodable, Sendable {
        let tag: String
        let line: Int?
        let status: String
        let message: String
    }
    struct Reference: Decodable, Sendable {
        let tag: String
        let line: Int?
    }
    let artNodes: Int
    let supported: [Entry]
    let unsupported: [Entry]
    let externalRefs: [Reference]

    static func read(_ json: String) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(json.utf8))
    }

    @MainActor
    func review() -> Bool {
        let alert = NSAlert()
        alert.messageText = artNodes > 1 ? "Import editable SVG artwork?" : "No editable artwork found"
        alert.informativeText = "\(max(0, artNodes - 1)) objects • \(unsupported.count) compatibility notes • \(externalRefs.count) external references left unresolved"
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 420, height: 200))
        scroll.hasVerticalScroller = true
        let text = NSTextView(frame: scroll.contentView.bounds)
        text.isEditable = false
        text.isRichText = false
        text.isVerticallyResizable = true
        text.autoresizingMask = [.width]
        text.textContainer?.widthTracksTextView = true
        text.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        let notes = (unsupported + supported).map { entry in
            let line = entry.line.map { "Line \($0) · " } ?? ""
            return "\(line)\(entry.tag) (\(entry.status))\n\(entry.message)"
        }
        text.string = notes.joined(separator: "\n\n")
        scroll.documentView = text
        alert.accessoryView = scroll
        if artNodes > 1 { alert.addButton(withTitle: "Import") }
        alert.addButton(withTitle: "Cancel")
        return alert.runModal() == .alertFirstButtonReturn && artNodes > 1
    }
}

enum LayoutSVGInput: Sendable {
    case file(URL)
    case clipboard(Data, inPlace: Bool)
}

extension LayoutWorkspaceModel {
    var canImportSVG: Bool {
        artworkInsertionReady && clipboardTask == nil && svgImportTask == nil && !document.isLocked
    }

    private func svgTargetIsCurrent(_ origin: LayoutGestureOrigin) -> Bool {
        guard artworkInsertionReady, !document.isLocked, let current = gestureOrigin() else { return false }
        return current.pageID == origin.pageID && current.revision == origin.revision
            && current.history.incarnationId() == origin.history.incarnationId()
    }

    @discardableResult
    func importSVG(_ url: URL, origin: LayoutGestureOrigin,
                   confirm: @escaping @MainActor (LayoutSVGReport) -> Bool) -> Task<Bool, Never>? {
        guard url.isFileURL else { return nil }
        return reviewSVG(.file(url), origin: origin, confirm: confirm)
    }

    func reviewSVG(_ input: LayoutSVGInput, origin: LayoutGestureOrigin,
                   confirm: @escaping @MainActor (LayoutSVGReport) -> Bool) -> Task<Bool, Never>? {
        guard canImportSVG, svgTargetIsCurrent(origin) else { return nil }
        let task = Task { [weak self, engine = document.engine] in
            defer { self?.svgImportTask = nil }
            do {
                let incarnation = origin.history.incarnationId()
                let revision = origin.revision
                let pageID = origin.pageID
                let (review, report) = try await Task.detached(priority: .userInitiated) {
                    let review: PreparedSvgReview
                    switch input {
                    case .file(let url):
                        let access = url.startAccessingSecurityScopedResource()
                        defer { if access { url.stopAccessingSecurityScopedResource() } }
                        review = try engine.artSvgPrepare(incarnation: incarnation, revision: revision,
                                                         pageId: pageID, path: url.path)
                    case .clipboard(let bytes, let inPlace):
                        review = try engine.artSvgPreparePaste(incarnation: incarnation, revision: revision,
                                                              pageId: pageID, bytes: bytes, inPlace: inPlace)
                    }
                    return (review, try LayoutSVGReport.read(review.reportJson()))
                }.value
                guard let self, !Task.isCancelled, !origin.history.isClosed() else { return false }
                guard svgTargetIsCurrent(origin) else {
                    refuse("The page changed. Review the SVG again before importing.")
                    return false
                }
                guard confirm(report), !Task.isCancelled else { return false }
                guard svgTargetIsCurrent(origin) else {
                    refuse("The page changed. Review the SVG again before importing.")
                    return false
                }
                var group = ""
                let changed = document.performScopedEngineEdit("Import Editable SVG",
                    expectedHistory: origin.history, onError: fail) { engine, admission in
                    group = try engine.artSvgApply(admission: admission, review: review)
                    return true
                }
                if changed {
                    clearError()
                    isolatedGroupID = nil
                    selectItems([group])
                    focusPageCanvas?()
                }
                return changed
            } catch {
                if !origin.history.isClosed() { self?.fail(error) }
                return false
            }
        }
        svgImportTask = task
        return task
    }
}

extension MapWindowController {
    @IBAction func importEditableSVG(_ sender: Any?) {
        guard isLayoutVisible, let model = layoutWorkspace?.model, model.canImportSVG,
              let origin = model.gestureOrigin() else { NSSound.beep(); return }
        let panel = NSOpenPanel()
        panel.title = "Import Editable SVG"
        panel.message = "Choose an SVG to import as a group on the selected page."
        panel.allowedContentTypes = [.svg]
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.importSVG(url, origin: origin) { [weak self] report in
            guard let self, self.isLayoutVisible, self.layoutWorkspace?.model === model else { return false }
            return report.review() && self.isLayoutVisible && self.layoutWorkspace?.model === model
        }
    }
}
