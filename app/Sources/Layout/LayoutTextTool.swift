// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

struct LayoutTextPress {
    let owner: DocumentLifecycleControl
    let pageID: String
    let start: CGPoint
    var end: CGPoint
    var bounds: CGRect {
        CGRect(x: min(start.x, end.x), y: min(start.y, end.y),
               width: abs(end.x - start.x), height: abs(end.y - start.y))
    }
}

/// One native editing session. Content and marked text stay private to the
/// editor until a commit. The page, node and editing history never retarget.
@MainActor
final class LayoutTextDraft: Identifiable {
    let id = UUID()
    let pageID: String
    let artID: String?
    private(set) var owner: DocumentLifecycleControl

    /// Only an explicit Save As keeps this history. An unrelated load or
    /// recovery, even with the same document and art IDs, cannot adopt a draft.
    func followFork(_ current: DocumentLifecycleControl) {
        guard !current.isClosed(), current.sharesHistoryWith(other: owner) else { return }
        owner = current
    }
    let anchor: CGPoint
    private(set) var box: CGRect?
    var frameScale = CGSize(width: 1, height: 1)

    /// The editor keeps its view, range and private undo stack through frame
    /// changes, including Undo. Never replace text storage to update wrapping.
    func followFrame(_ target: TypographyTarget) {
        guard target.fromEditor, target.record.text.node.id == artID, !composing, !changed,
              box != nil, let width = target.framePoints("w"), let height = target.framePoints("h") else { return }
        box = CGRect(origin: anchor, size: CGSize(width: width * frameScale.width, height: height * frameScale.height))
    }

    let inset: Double
    let original: String
    let family: String
    let sizePt: Double
    let localSizePt: Double
    let pending = PendingTerrainEdit()
    var content: String
    var selectedUTF16: NSRange
    var composing = false

    init(pageID: String, artID: String? = nil, owner: DocumentLifecycleControl, anchor: CGPoint, box: CGRect?,
         content: String = "", family: String = "Helvetica", sizePt: Double = 18, inset: Double = 0, localSizePt: Double? = nil) {
        self.pageID = pageID; self.artID = artID; self.owner = owner
        self.anchor = anchor; self.box = box; self.original = content; self.content = content
        self.selectedUTF16 = NSRange(location: (content as NSString).length, length: 0)
        self.family = family; self.sizePt = sizePt; self.inset = inset
        self.localSizePt = localSizePt ?? sizePt
    }

    var changed: Bool { !content.utf8.elementsEqual(original.utf8) }

    /// AppKit counts UTF-16; host context counts Unicode scalars. Only
    /// complete, nonempty character selections on committed content are sent.
    func selection(_ selected: NSRange) -> HostContextPayload.TextRange? {
        guard !changed, !composing, let artID, selected.length > 0,
              let range = Range(selected, in: content),
              content.indices.contains(range.lowerBound),
              range.upperBound == content.endIndex || content.indices.contains(range.upperBound) else { return nil }
        let scalars = content.unicodeScalars
        return .init(artID: artID, start: scalars.distance(from: scalars.startIndex, to: range.lowerBound),
                     end: scalars.distance(from: scalars.startIndex, to: range.upperBound))
    }
}

private struct PageTextRecord: Decodable {
    struct Node: Decodable {
        struct Kind: Decodable {
            struct Font: Decodable { let family: String; let size_pt: Double }
            struct Frame: Decodable {
                let type: String
                let w: Double?
                let h: Double?
                let inset: Double?
            }
            let anchor: [Double]
            let frame: Frame?
            let font: Font
            let content: String
        }
        let kind: Kind
    }
    let node: Node
    static func read(_ id: String, engine: Engine) throws -> Self {
        try JSONDecoder().decode(Self.self, from: Data(engine.artTextGet(artId: id).utf8))
    }
}

extension LayoutWorkspaceModel {
    func textDown(at point: CGPoint) {
        let owner = document.engine.documentLifecycleControl()
        guard !owner.isClosed() else { return }
        guard let page = selectedPage, let geometry = pageGeometry, geometry.trim.contains(point) else { return }
        guard !document.isLocked else { refuse("Unlock the document to add text."); return }
        let start = geometry.pagePoint(point)
        textPress = LayoutTextPress(owner: owner, pageID: page.id, start: start, end: start)
    }

    func textDragged(to point: CGPoint) {
        guard let geometry = pageGeometry else { return }
        textPress?.end = geometry.pagePoint(point)
    }

    func textUp() {
        guard let press = textPress else { return }
        textPress = nil
        guard ownsTextGesture(press.owner), press.pageID == selectedPage?.id, let geometry = pageGeometry else { return }
        let box = press.bounds
        let area = min(box.width, box.height) * geometry.scale >= Self.dragThresholdView
        if !area, editText(at: geometry.viewPoint(press.start), owner: press.owner) { return }
        clearError()
        setSelection([])
        textDraft = LayoutTextDraft(pageID: press.pageID, owner: press.owner,
                                    anchor: area ? box.origin : press.start, box: area ? box : nil)
    }

    /// Return true for any text we hit, including a locked one: falling
    /// through must not create another text box at the same location.
    func editText(at point: CGPoint) -> Bool {
        editText(at: point, owner: document.engine.documentLifecycleControl())
    }

    private func ownsTextGesture(_ owner: DocumentLifecycleControl) -> Bool {
        !owner.isClosed() && owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
    }

    private func editText(at point: CGPoint, owner: DocumentLifecycleControl) -> Bool {
        guard ownsTextGesture(owner) else { return true }
        guard let page = selectedPage, let geometry = pageGeometry,
              let id = hitItem(at: geometry.pagePoint(point), tolerancePt: Self.hitToleranceView / geometry.scale),
              let item = pageItems.first(where: { $0.id == id }), item.kind == .text else { return false }
        return beginEditingText(item, on: page, owner: owner)
    }

    private func beginEditingText(_ item: LayoutArtItem, on page: LayoutPageSummary, owner: DocumentLifecycleControl) -> Bool {
        let id = item.id
        if textDraft?.artID == id { return true }
        guard finishTextEditing() else { return true }
        guard !document.isLocked, item.isSelectable else { refuse("Unlock the text and its document to edit it."); return true }
        do {
            let kind = try PageTextRecord.read(id, engine: document.engine).node.kind
            // A text record stores its own anchor and the unwrapped area
            // box. Glyph bounds alone cannot recover either of them.
            var transform = CGAffineTransform.identity
            var target: LayoutArtItem? = item
            while let node = target, node.transform.count == 6 {
                let t = node.transform
                transform = transform.concatenating(CGAffineTransform(a: t[0], b: t[1], c: t[2], d: t[3], tx: t[4], ty: t[5]))
                target = node.parentID.flatMap { id in pageItems.first { $0.id == id } }
            }
            let local = CGPoint(x: kind.anchor[0], y: kind.anchor[1])
            let origin = local.applying(transform)
            let scaleX = hypot(transform.a, transform.b), scaleY = hypot(transform.c, transform.d)
            let box: CGRect?
            if let frame = kind.frame, frame.type == "area", let w = frame.w, let h = frame.h {
                box = CGRect(origin: origin, size: CGSize(width: w * scaleX, height: h * scaleY))
            } else { box = nil }
            let anchor = box?.origin ?? CGPoint(x: item.bounds.minX, y: origin.y)
            guard ownsTextGesture(owner) else { return true }
            clearError(); cancelDrag(); setSelection([id])
            textDraft = LayoutTextDraft(pageID: page.id, artID: id, owner: owner,
                                        anchor: anchor, box: box, content: kind.content,
                                        family: kind.font.family, sizePt: kind.font.size_pt * scaleY,
                                        inset: (kind.frame?.inset ?? 0) * scaleX, localSizePt: kind.font.size_pt)
            textDraft?.frameScale = CGSize(width: scaleX, height: scaleY)
        } catch { fail(error) }
        return true
    }

    func updateText(_ draft: LayoutTextDraft, content: String, composing: Bool, selected: NSRange) {
        guard textDraft === draft else { return }
        draft.followFork(document.engine.documentLifecycleControl())
        draft.selectedUTF16 = selected
        draft.content = content
        draft.composing = composing
        textSelectionBytes = draft.typographyBytes(selected)
        typographyDraftPending = draft.changed || composing
        document.state.selectedTextRange = draft.selection(selected)
        guard draft.changed || composing else { draft.pending.clear(); return }
        // This throwing registry also owns native inspector fields. Save,
        // close and autosave all validate it before taking their snapshot.
        draft.pending.set(in: document.inspectorEdits, validate: { [weak self, weak draft] in
            guard let self, let draft else { return }
            try self.validateText(draft)
        }, commit: { [weak self, weak draft] in
            guard let self, let draft else { return }
            try self.commitText(draft)
        }, discard: { [weak self, weak draft] in
            guard let self, self.textDraft === draft else { return }
            self.dismissText()
        })
    }

    /// Preserve the user's exact selection when committing privately typed
    /// characters before formatting. Reopen geometry and contents by the id
    /// actually committed, within the original document incarnation.
    func commitForTypography() {
        guard let draft = textDraft, !draft.composing, ownsTextGesture(draft.owner),
              let page = selectedPage, page.id == draft.pageID else { return }
        let selected = draft.selectedUTF16
        guard finishTextEditing(), ownsTextGesture(draft.owner), let item = selectedText,
              draft.artID == nil || draft.artID == item.id else { return }
        _ = beginEditingText(item, on: page, owner: draft.owner)
        guard let next = textDraft, next.original.utf8.elementsEqual(draft.content.utf8) else { return }
        updateText(next, content: next.original, composing: false, selected: selected)
    }

    @discardableResult func finishTextEditing() -> Bool {
        guard let draft = textDraft else { return true }
        do {
            if draft.changed || draft.composing { try commitText(draft) } else { dismissText() }
            return true
        } catch { fail(error); return false }
    }

    func dismissText() {
        textDraft?.pending.clear()
        textDraft = nil
        textSelectionBytes = nil
        typographyDraftPending = false
        document.state.selectedTextRange = nil
        clearError()
    }

    private func validateText(_ draft: LayoutTextDraft) throws {
        draft.followFork(document.engine.documentLifecycleControl())
        guard !draft.composing else { throw textError("Finish or cancel the input composition before saving the page text.") }
        guard ownsTextGesture(draft.owner) else {
            throw textError("The document was replaced. Copy or discard this draft before editing the reopened map.")
        }
        guard !document.isLocked else { throw textError("Unlock this document to save the page text.") }
        if let id = draft.artID {
            let stored = try PageTextRecord.read(id, engine: document.engine).node.kind.content
            guard stored.utf8.elementsEqual(draft.original.utf8) else {
                throw textError("The text changed since editing began. Copy or discard this draft and reopen the current text.")
            }
        }
    }

    private func commitText(_ draft: LayoutTextDraft) throws {
        var refusal: Error?
        var added: String?
        document.performScopedEngineEdit(draft.artID == nil ? "Add Page Text" : "Edit Page Text",
                                         expectedHistory: draft.owner, onError: { refusal = $0 }) { engine, admission in
            try validateText(draft)
            guard draft.changed else { return false }
            if let id = draft.artID {
                return try engine.artTextSetContentNative(admission: admission, artId: id,
                                                          original: draft.original, content: draft.content)
            }
            var spec: [String: Any] = ["at_pt": [draft.anchor.x, draft.anchor.y], "content": draft.content,
                                       "font": ["family": draft.family, "size_pt": draft.sizePt] as [String: Any]]
            if let box = draft.box { spec["frame"] = ["type": "area", "w": box.width, "h": box.height] as [String: Any] }
            let data = try JSONSerialization.data(withJSONObject: spec)
            let json = try engine.artAddTextNative(admission: admission, pageId: draft.pageID, specJson: String(decoding: data, as: UTF8.self))
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
            return true
        }
        if let refusal { throw refusal }
        dismissText()
        if let added { selectItems([added]) }
    }

    private func textError(_ message: String) -> NSError {
        NSError(domain: "com.bettercartography.layout.text", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
    }
}
