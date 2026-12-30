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
        let code: String?
        let convertedFrom: String?
        let message: String
    }
    struct Reference: Decodable, Sendable {
        let attribute: String?
        let href: String?
        let tag: String
        let line: Int?
    }
    let sizePt: [Double]
    let unit: String
    let artNodes: Int
    let supported: [Entry]
    let unsupported: [Entry]
    let externalRefs: [Reference]

    static func read(_ json: String) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(json.utf8))
    }

    var counts: String {
        let entries = supported + unsupported
        let listed = entries.filter { $0.code != "truncated" }
        let counts = Dictionary(grouping: listed, by: \.status).mapValues(\.count)
        let label = listed.count == entries.count ? "Features" : "Partial feature counts"
        return "\(label) · \(counts["editable", default: 0]) editable · \(counts["partial", default: 0]) changed or flattened · \(counts["skipped", default: 0]) skipped"
    }

    var referenceSummary: String {
        let listed = externalRefs.filter { $0.attribute != "truncated" }.count
        let prefix = listed == externalRefs.count ? "" : "At least "
        let noun = listed == 1 ? "external reference" : "external references"
        return "\(prefix)\(listed) \(noun) left unresolved."
    }

    var details: String {
        let references = externalRefs.map { ref in
            if ref.attribute == "truncated" { return ref.href ?? "Additional references omitted" }
            return (ref.line.map { "Line \($0) · " } ?? "") + ref.tag + " · external reference left unresolved"
        }
        let notes = (unsupported + supported).map { entry in
            if entry.code == "truncated" { return entry.message }
            let line = entry.line.map { "Line \($0) · " } ?? ""
            let conversion = entry.convertedFrom.map { " · converted from \($0)" } ?? ""
            return "\(line)\(entry.tag) (\(entry.status))\(conversion)\n\(entry.message)"
        }
        return (references + notes).joined(separator: "\n\n")
    }

    @MainActor
    func review(placement: String? = nil) -> Bool {
        let alert = NSAlert()
        alert.messageText = artNodes > 1 ? "Import editable SVG artwork?" : "No editable artwork found"
        let size = sizePt.map { $0.formatted(.number.precision(.fractionLength(0...2))) }.joined(separator: " × ")
        let objects = artNodes == 2 ? "1 object" : "\(max(0, artNodes - 1)) objects"
        alert.informativeText = """
        \(objects) · \(size) pt · width unit “\(unit)”
        \(counts)
        \(referenceSummary) No remote resources will be loaded.
        """
        if let placement { alert.informativeText += "\n" + placement }
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 420, height: 200))
        scroll.hasVerticalScroller = true
        let text = NSTextView(frame: scroll.contentView.bounds)
        text.isEditable = false
        text.isRichText = false
        text.isVerticallyResizable = true
        text.autoresizingMask = [.width]
        text.textContainer?.widthTracksTextView = true
        text.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        text.setAccessibilityLabel("SVG compatibility details")
        text.string = details
        scroll.documentView = text
        alert.accessoryView = scroll
        if artNodes > 1 { alert.addButton(withTitle: "Import") }
        alert.addButton(withTitle: "Cancel").keyEquivalent = "\u{1b}"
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
                if !Task.isCancelled, !origin.history.isClosed() { self?.fail(error) }
                return false
            }
        }
        svgImportTask = task
        return task
    }
}

extension MapWindowController {
    @IBAction func importEditableSVG(_ sender: Any?) {
        guard studio.mode != .proof, isLayoutVisible, let model = layoutWorkspace?.model, model.canImportSVG,
              let origin = model.gestureOrigin() else { NSSound.beep(); return }
        let panel = NSOpenPanel()
        panel.title = "Import Editable SVG"
        panel.message = "Choose an SVG to import as a group on the selected page."
        panel.allowedContentTypes = [.svg]
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url, isLayoutVisible, studio.mode != .proof,
              layoutWorkspace?.model === model else { return }
        model.importSVG(url, origin: origin) { [weak self] report in
            guard let self, self.isLayoutVisible, self.layoutWorkspace?.model === model else { return false }
            return report.review() && self.isLayoutVisible && self.layoutWorkspace?.model === model
        }
    }
}
