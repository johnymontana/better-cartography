// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Editing chrome on the pasteboard. The committed artwork remains entirely
/// engine-rendered. NSTextView supplies its native caret, ranges and IME.
struct LayoutTextOverlay: View {
    let model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    let geometry: LayoutPageGeometry
    let canvas: CGSize

    @ViewBuilder var body: some View {
        if let draft = model.textDraft, draft.pageID == page.id {
            let font = max(1, min(draft.sizePt * geometry.scale, 512))
            let anchor = geometry.viewPoint(draft.anchor)
            let typography = model.typographyTarget()?.record
            let box = draft.box.map(geometry.viewRect)
            let drawn = draft.artID.flatMap { id in model.pageItems.first { $0.id == id } }.map { geometry.viewRect($0.bounds) }
            let bounds = Self.editorBounds(anchor: anchor, box: box, drawn: drawn, font: font, canvas: canvas)
            LayoutTextEditor(draft: draft, model: model, scale: geometry.scale, fontSize: font, typography: typography)
                .id(draft.id)
                .frame(width: bounds.width, height: bounds.height)
                .overlay { RoundedRectangle(cornerRadius: 2).stroke(Color.accentColor).allowsHitTesting(false) }
                .offset(x: bounds.minX, y: bounds.minY)
        } else if let press = model.textPress, press.pageID == page.id {
            let rect = geometry.viewRect(press.bounds)
            Rectangle().strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 1, dash: [4, 2]))
                .frame(width: rect.width, height: rect.height)
                .offset(x: rect.minX, y: rect.minY)
                .allowsHitTesting(false)
        }
    }
    /// A point title may grow immediately after a font or range edit. Cover its
    /// entire committed drawing while TextKit owns the caret. Preserve an area
    /// text's authored width so its line breaks remain stable.
    static func editorBounds(anchor: CGPoint, box: CGRect?, drawn: CGRect?, font: CGFloat, canvas: CGSize) -> CGRect {
        var frame = CGRect(x: anchor.x, y: anchor.y - (box == nil ? font : 0),
                           width: box?.width ?? 250, height: max(48, box?.height ?? font * 3))
        if box == nil, let drawn, !drawn.isEmpty {
            frame = frame.union(drawn.insetBy(dx: -4, dy: -3))
        }
        let x = min(max(0, frame.minX), max(0, canvas.width - 1))
        let y = min(max(0, frame.minY), max(0, canvas.height - 48))
        return CGRect(x: x, y: y, width: max(1, min(frame.maxX - x, canvas.width - x)),
                      height: max(48, min(frame.maxY - y, canvas.height - y)))
    }
}

struct LayoutTextEditor: NSViewRepresentable {
    let draft: LayoutTextDraft
    let model: LayoutWorkspaceModel
    let scale: CGFloat
    let fontSize: CGFloat
    var typography: TypographyRecord? = nil

    func makeCoordinator() -> Coordinator { Coordinator(draft, model: model) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 160, height: 48))
        scroll.scrollerStyle = .overlay
        scroll.hasHorizontalScroller = true
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        let text = LayoutTitleTextView(frame: scroll.contentView.bounds)
        text.isRichText = false
        text.importsGraphics = false
        text.allowsUndo = true
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        text.isVerticallyResizable = true
        text.maxSize = CGSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        text.font = NSFont(name: draft.family, size: fontSize) ?? .systemFont(ofSize: fontSize)
        text.configureWrapping(box: draft.box, inset: draft.inset, zoom: scale)
        text.setAccessibilityLabel("Page text")
        text.string = draft.content
        text.setSelectedRange(draft.selectedUTF16)
        text.delegate = context.coordinator
        let coordinator = context.coordinator
        Task { @MainActor [weak text, weak coordinator] in
            if let text { coordinator?.sync(text) }
        }
        text.compositionChanged = { [weak coordinator = context.coordinator] text in coordinator?.sync(text) }
        text.finish = { [weak model] in
            if let model, model.finishTextEditing() { model.focusPageCanvas?() }
        }
        scroll.documentView = text
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? LayoutTitleTextView else { return }
        view.configureWrapping(box: draft.box, inset: draft.inset, zoom: scale)
        if let typography, !draft.changed, !draft.composing {
            view.displayTypography(typography, scale: fontSize / max(draft.localSizePt, 0.001))
        } else {
            view.typographyKey = nil
            if draft.artID == nil, view.font?.pointSize != fontSize {
                view.font = NSFont(name: draft.family, size: fontSize) ?? .systemFont(ofSize: fontSize)
            }
        }
    }

    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        let draft: LayoutTextDraft
        weak var model: LayoutWorkspaceModel?
        init(_ draft: LayoutTextDraft, model: LayoutWorkspaceModel) { self.draft = draft; self.model = model }
        func sync(_ view: NSTextView) {
            model?.updateText(draft, content: view.string, composing: view.hasMarkedText(), selected: view.selectedRange())
        }
        func textDidChange(_ notification: Notification) {
            if let view = notification.object as? NSTextView { sync(view) }
        }
        func textViewDidChangeSelection(_ notification: Notification) {
            if let view = notification.object as? NSTextView { sync(view) }
        }
    }
}

final class LayoutTitleTextView: NSTextView {
    fileprivate var typographyKey: String?
    var finish: (() -> Void)?
    var compositionChanged: ((NSTextView) -> Void)?
    private let typingUndo = UndoManager()
    private var compositionOriginal: String?
    override var undoManager: UndoManager? { typingUndo }

    // NSWindow would otherwise resolve the Edit menu against document
    // history. Keep these actions local even when there is nothing to undo.
    @objc func undo(_ sender: Any?) {
        guard !hasMarkedText(), typingUndo.canUndo else { return }
        typingUndo.undo()
    }

    @objc func redo(_ sender: Any?) {
        guard !hasMarkedText(), typingUndo.canRedo else { return }
        typingUndo.redo()
    }

    override func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(undo(_:)):
            item.title = typingUndo.undoMenuItemTitle
            return !hasMarkedText() && typingUndo.canUndo
        case #selector(redo(_:)):
            item.title = typingUndo.redoMenuItemTitle
            return !hasMarkedText() && typingUndo.canRedo
        default: return super.validateMenuItem(item)
        }
    }

    /// The scroll viewport can clip a long title or a box at the edge of
    /// the canvas. It must never determine where the underlying text wraps.
    func configureWrapping(box: CGRect?, inset: CGFloat, zoom: CGFloat) {
        guard let container = textContainer else { return }
        let padding = inset * zoom
        let width = box.map { max(1, $0.width * zoom - 2 * padding) } ?? .greatestFiniteMagnitude
        container.widthTracksTextView = false
        container.lineFragmentPadding = 0
        let size = CGSize(width: width, height: CGFloat.greatestFiniteMagnitude)
        if container.containerSize != size { container.containerSize = size }
        textContainerInset = CGSize(width: padding, height: padding)
        isHorizontallyResizable = box == nil
        autoresizingMask = box == nil ? [] : [.width]
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil {
            Task { @MainActor [weak self] in
                guard let self, let window = self.window else { return }
                window.makeFirstResponder(self)
            }
        }
    }

    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        if !hasMarkedText() {
            let replacement = replacementRange.location == NSNotFound ? self.selectedRange() : replacementRange
            let content = self.string as NSString
            if replacement.location <= content.length && replacement.length <= content.length - replacement.location {
                compositionOriginal = content.substring(with: replacement)
            }
        }
        super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange)
        compositionChanged?(self)
    }

    override func unmarkText() {
        super.unmarkText()
        compositionOriginal = nil
        compositionChanged?(self)
    }

    override func insertText(_ string: Any, replacementRange: NSRange) {
        super.insertText(string, replacementRange: replacementRange)
        compositionOriginal = nil
        compositionChanged?(self)
    }

    override func cancelOperation(_ sender: Any?) {
        if hasMarkedText() {
            let range = markedRange()
            let original = compositionOriginal ?? ""
            insertText(original, replacementRange: range)
        } else { finish?() }
    }
}

extension LayoutTitleTextView {
    static func editorFont(_ family: String, size: Double, weight: Double, italic: Bool) -> NSFont {
        let pt = min(512, max(1, size))
        let traits: NSFontTraitMask = italic ? [.italicFontMask] : []
        // NSFontManager has 0…15 weight values, regular=5 and bold=9.
        let nativeWeight = min(15, max(0, Int((5 + (weight - 400) / 75).rounded())))
        return NSFontManager.shared.font(withFamily: family, traits: traits, weight: nativeWeight, size: pt)
            ?? NSFont(name: family, size: pt) ?? .systemFont(ofSize: pt)
    }

    /// Paint the editing overlay from the stored, resolved run values. Updating
    /// typography must preserve the NSTextView's selection and IME ownership.
    func displayTypography(_ record: TypographyRecord, scale: Double) {
        guard !hasMarkedText(), let storage = textStorage,
              let content = record.text.node.kind["content"]?.stringValue, content.utf8.elementsEqual(string.utf8),
              let base = record.text.node.kind["font"]?.objectValue else { return }
        func font(_ family: String, _ size: Double, _ weight: Double, _ italic: Bool) -> NSFont {
            Self.editorFont(family, size: size * scale, weight: weight, italic: italic)
        }
        let family = base["family"]?.stringValue ?? "Helvetica"
        let size = base["size_pt"]?.doubleValue ?? 12
        let weight = base["weight"]?.doubleValue ?? 400
        let italic = base["italic"]?.boolValue ?? false
        let tracking = record.text.node.kind["tracking_pt"]?.doubleValue ?? 0
        // Skip unchanged storage to keep keyboard navigation and undo independent.
        let key = "\(record.text.node.id)#\(record.revision)#\(scale)"
        guard typographyKey != key else { return }
        typographyKey = key
        storage.beginEditing()
        defer { storage.endEditing() }
        let all = NSRange(location: 0, length: storage.length)
        let paragraph = NSMutableParagraphStyle()
        let kind = record.text.node.kind
        switch kind["align"]?.stringValue {
        case "center": paragraph.alignment = .center
        case "right": paragraph.alignment = .right
        default: paragraph.alignment = .left
        }
        paragraph.paragraphSpacingBefore = (kind["space_before_pt"]?.doubleValue ?? 0) * scale
        paragraph.paragraphSpacing = (kind["space_after_pt"]?.doubleValue ?? 0) * scale
        paragraph.headIndent = (kind["indent_pt"]?.doubleValue ?? 0) * scale
        paragraph.firstLineHeadIndent = paragraph.headIndent
        if let leading = kind["leading_pt"]?.doubleValue {
            paragraph.minimumLineHeight = leading * scale
            paragraph.maximumLineHeight = leading * scale
        }
        storage.addAttributes([.font: font(family,size,weight,italic), .kern: tracking * scale,
                               .paragraphStyle: paragraph], range: all)
        for run in record.text.node.kind["runs"]?.arrayValue ?? [] {
            guard let r = run.objectValue, let offsets = r["range"]?.arrayValue, offsets.count == 2,
                  let start = offsets[0].doubleValue, let end = offsets[1].doubleValue,
                  let lo = content.utf8.index(content.utf8.startIndex, offsetBy: Int(start), limitedBy: content.utf8.endIndex),
                  let hi = content.utf8.index(content.utf8.startIndex, offsetBy: Int(end), limitedBy: content.utf8.endIndex) else { continue }
            let p = r["props"]?.objectValue ?? [:]
            storage.addAttributes([.font: font(p["font"]?.stringValue ?? family, p["size_pt"]?.doubleValue ?? size,
                                               p["weight"]?.doubleValue ?? weight, p["italic"]?.boolValue ?? italic),
                                   .kern: (p["tracking_pt"]?.doubleValue ?? tracking) * scale],
                                  range: NSRange(lo..<hi, in: content))
        }
    }
}
