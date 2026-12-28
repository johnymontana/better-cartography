// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Keep both treatments on one inspected title. A request for a specific
/// multi-step recipe continues through normal layout proposals.
struct PageTypography: Sendable {
    static let skill = "page-typography"
    static func matches(_ text: String) -> Bool {
        guard ["compare ", "try ", "show me ", "propose ", "give me "].contains(where: text.hasPrefix),
              ["two ", "compare ", "a pair of "].contains(where: text.contains) else { return false }
        return ["title treatments without moving", "title treatments on the page", "selected title",
                "page title styles", "title type sizes", "page title treatments", "page typography",
                "title hierarchies"].contains(where: text.contains)
    }

    private var revision: UInt64?
    private var pages: Set<String> = []
    private var selected: [String]?
    private var activePage: String?
    private var candidates: [String: String] = [:]
    private var titles: Set<String> = []
    private var records: Set<String> = []
    private var layouts: Set<String> = []
    private var fontsOK = false

    mutating func note(_ operation: String, arguments: String, result: JSONValue, at current: UInt64) {
        if revision != current { self = Self(); revision = current }
        switch operation {
        case "page.tree.list":
            pages = Set(result.arrayValue?.compactMap { $0["id"]?.stringValue } ?? [])
        case "host.selection.get":
            selected = result["selected_art_ids"]?.arrayValue?.compactMap(\.stringValue) ?? []
            activePage = result["active_page_id"]?.stringValue
        case "art.tree.list":
            candidates = [:]
            titles = []
            for item in result.arrayValue ?? [] {
                guard let node = item["node"], node["kind"]?["type"] == .string("text"),
                      node["locked"] == .bool(false), node["visible"] == .bool(true),
                      let id = node["id"]?.stringValue, let page = item["page_id"]?.stringValue else { continue }
                candidates[id] = page
                if ["title", "map title"].contains(node["name"]?.stringValue?.lowercased() ?? "") { titles.insert(id) }
            }
        case "art.text.get":
            if let id = result["node"]?["id"]?.stringValue { records.insert(id) }
        case "art.text_layout.get":
            if let id = (try? JSONValue.parse(arguments))?["art_id"]?.stringValue,
               result["overset"] == .bool(false), result["substituted"] == .bool(false),
               result["resolved_family"]?.stringValue != nil { layouts.insert(id) }
        case "art.font_report.get":
            let fonts = result["fonts"]?.arrayValue ?? []
            fontsOK = !fonts.isEmpty && result["truncated_fonts"] == .integer(0) && fonts.allSatisfy {
                $0["missing_glyphs"] == .integer(0) && $0["substituted"] == .bool(false)
            }
        default: break
        }
    }

    func permits(_ arguments: String, at current: UInt64) -> Bool {
        guard revision == current, fontsOK, let selected,
              let proposal = try? JSONValue.parse(arguments),
              let first = proposal["steps"]?.arrayValue, first.count == 1,
              let second = proposal["alternative_steps"]?.arrayValue, second.count == 1,
              let id = first[0]["arguments"]?["art_id"]?.stringValue,
              let page = candidates[id], pages.contains(page), activePage == nil || activePage == page,
              selected == [id] || (selected.isEmpty && titles == [id] && (activePage != nil || pages.count == 1)),
              records.contains(id), layouts.contains(id), first != second else { return false }
        return (first + second).allSatisfy { step in
            guard step["operation"] == .string("art.text.set"),
                  let fields = step["arguments"]?.objectValue, Set(fields.keys) == ["art_id", "font"],
                  fields["art_id"] == .string(id), let font = fields["font"]?.objectValue else { return false }
            return !font.isEmpty && Set(font.keys).isSubset(of: ["size_pt", "weight"])
                && font.values.allSatisfy { ($0.doubleValue ?? 0) > 0 }
        }
    }
}
