// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine

struct TypographyRecord: Decodable {
    struct Selection: Decodable {
        let range: [Int]
        let caret: Bool
        let common: [String: JSONValue]
        let mixed, overrides: [String]
        let char_style: String?
        let mixed_style: Bool
        struct Substitution: Decodable, Identifiable {
            struct Request: Decodable, Hashable { let family: String; let weight: Int; let italic: Bool }
            var id: Request { requested }
            let requested: Request
            let resolved_family: String?
        }
        let substitutions: [Substitution]
        let expanded_frame: JSONValue?
    }
    struct Text: Decodable {
        struct Node: Decodable {
            let id, name: String
            let kind: [String: JSONValue]
        }
        struct StyleLink: Decodable { let id, name: String }
        struct Layout: Decodable {
            let overset: Bool
            let line_count, visible_line_count, glyph_count, visible_glyph_count: Int
        }
        let node: Node
        let layout: Layout
        let selection: Selection
        let paragraph_style: StyleLink?
        let overrides: [String]?
    }
    let revision: UInt64
    let text: Text

    var excerpt: String {
        guard let content = text.node.kind["content"]?.stringValue, text.selection.range.count == 2 else { return "" }
        return String(decoding: content.utf8.dropFirst(text.selection.range[0])
            .prefix(text.selection.range[1] - text.selection.range[0]), as: UTF8.self)
    }
}

struct TypographyLibrary: Decodable {
    struct Entry: Decodable, Identifiable {
        struct Style: Decodable { let id, name, kind: String; let based_on: String? }
        let style: Style
        let text_count, run_count: Int
        var id: String { style.id }
    }
    let revision: UInt64
    let styles: [Entry]

    func children(of entry: Entry) -> [Entry] { styles.filter { $0.style.based_on == entry.id } }
    func replacements(for entry: Entry) -> [Entry] {
        styles.filter { other in
            guard other.style.kind == entry.style.kind else { return false }
            var ancestor: Entry? = other
            var visited = Set<String>()
            while let style = ancestor {
                if style.id == entry.id || !visited.insert(style.id).inserted { return false }
                ancestor = style.style.based_on.flatMap { parent in styles.first { $0.id == parent } }
            }
            return true
        }
    }
}

struct TypographyTarget {
    let key: String
    let owner: DocumentLifecycleControl
    let record: TypographyRecord
    let fromEditor: Bool
    var bytes: JSONValue { .array(record.text.selection.range.map { .integer(Int64($0)) }) }

    var scope: String {
        if !fromEditor { return "All characters" }
        let prefix = record.text.selection.caret ? "Character at caret" : "Selection"
        return "\(prefix) · “\(record.excerpt.prefix(36))”"
    }
}

extension LayoutWorkspaceModel {
    var selectedText: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, items[0].kind == .text else { return nil }
        return items[0]
    }

    /// The field, library and artwork share one inspected incarnation and
    /// revision. Marked or privately changed text has no committed byte range.
    func typographyTarget() -> TypographyTarget? {
        guard let item = selectedText else { return nil }
        let owner = document.engine.documentLifecycleControl()
        guard !owner.isClosed() else { return nil }
        let range: [Int]?
        if let draft = textDraft {
            guard draft.artID == item.id, !typographyDraftPending, !draft.changed, !draft.composing,
                  draft.owner.incarnationId() == owner.incarnationId(), let selected = textSelectionBytes else { return nil }
            range = selected
        } else { range = nil }
        let encoded = range.map { JSONValue.array($0.map { .integer(Int64($0)) }).jsonText }
        let scope = "\(owner.incarnationId())#\(item.id)#\(encoded ?? "object")"
        let cacheKey = "\(scope)#\(document.state.refreshGeneration)"
        if let cached = cachedTypography, cached.key == cacheKey { return cached.target }
        guard let json = try? document.engine.typographyInspect(artId: item.id, rangeJson: encoded),
              let record = try? JSONDecoder().decode(TypographyRecord.self, from: Data(json.utf8)) else { return nil }
        if let draft = textDraft {
            guard let content = record.text.node.kind["content"]?.stringValue,
                  content.utf8.elementsEqual(draft.original.utf8) else { return nil }
        }
        // A host refresh invalidates the inspection cache. Only a changed revision, selection or
        // document invalidates the editor's target, including an open style library sheet.
        let target = TypographyTarget(key: "\(scope)#\(record.revision)", owner: owner, record: record, fromEditor: range != nil)
        textDraft?.followFrame(target)
        cachedTypography = (cacheKey, target)
        return target
    }

    func typeLibrary() -> TypographyLibrary? {
        let key = "\(session() ?? "")#\(document.state.refreshGeneration)"
        if cachedTypeLibrary?.key == key { return cachedTypeLibrary?.record }
        guard let json = try? document.engine.typographyLibrary(),
              let record = try? JSONDecoder().decode(TypographyLibrary.self, from: Data(json.utf8)) else { return nil }
        cachedTypeLibrary = (key, record)
        return record
    }

    @discardableResult func applyType(_ action: [String: JSONValue], label: String, revision: UInt64,
                                       owner: DocumentLifecycleControl, selection target: TypographyTarget? = nil) -> Bool {
        if let target, typographyTarget()?.key != target.key {
            refuse("The text selection changed. Review the current range before applying this edit.")
            return false
        }
        var accepted = true
        document.performScopedEngineEdit(label, expectedHistory: owner, onError: { accepted = false; self.fail($0) }) { engine, admission in
            try engine.typographyEdit(admission: admission, expectedRevision: revision, editJson: JSONValue.object(action).jsonText)
        }
        if accepted { clearError() }
        return accepted
    }
}

extension LayoutTextDraft {
    /// UTF-16 input from AppKit becomes an exact UTF-8 byte range, including
    /// an insertion caret. Never split a composed character or normalize text.
    func typographyBytes(_ selected: NSRange) -> [Int]? {
        guard !changed, !composing, let range = Range(selected, in: content) else { return nil }
        let valid = { (index: String.Index) in index == self.content.endIndex || self.content.indices.contains(index) }
        guard valid(range.lowerBound), valid(range.upperBound) else { return nil }
        return [content.utf8.distance(from: content.startIndex, to: range.lowerBound),
                content.utf8.distance(from: content.startIndex, to: range.upperBound)]
    }
}
