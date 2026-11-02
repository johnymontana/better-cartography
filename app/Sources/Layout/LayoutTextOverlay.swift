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
            let box = draft.box.map(geometry.viewRect)
            // A point-text anchor is a baseline. An area starts at the
            // corner of its frame. Leave room to type even in tiny frames.
            let x = min(max(0, anchor.x), max(0, canvas.width - 1))
            let y = min(max(0, anchor.y - (box == nil ? font : 0)), max(0, canvas.height - 48))
            let width = max(1, min(box?.width ?? 250, canvas.width - x))
            let height = min(max(48, box?.height ?? (font * 3)), max(48, canvas.height - y))
            LayoutTextEditor(draft: draft, model: model, scale: geometry.scale, fontSize: font)
                .id(draft.id)
                .frame(width: width, height: height)
                .overlay { RoundedRectangle(cornerRadius: 2).stroke(Color.accentColor).allowsHitTesting(false) }
                .offset(x: x, y: y)
        } else if let press = model.textPress, press.pageID == page.id {
            let rect = geometry.viewRect(press.bounds)
            Rectangle().strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 1, dash: [4, 2]))
                .frame(width: rect.width, height: rect.height)
                .offset(x: rect.minX, y: rect.minY)
                .allowsHitTesting(false)
        }
    }
}

struct LayoutTextEditor: NSViewRepresentable {
    let draft: LayoutTextDraft
    let model: LayoutWorkspaceModel
    let scale: CGFloat
    let fontSize: CGFloat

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
        text.setSelectedRange(NSRange(location: (draft.content as NSString).length, length: 0))
        text.delegate = context.coordinator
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
        if view.font?.pointSize != fontSize {
            view.font = NSFont(name: draft.family, size: fontSize) ?? .systemFont(ofSize: fontSize)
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
    var finish: (() -> Void)?
    var compositionChanged: ((NSTextView) -> Void)?
    private let typingUndo = UndoManager()
    private var compositionOriginal: String?
    override var undoManager: UndoManager? { typingUndo }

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
