// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A placement comparison protects the whole main map, even when the
/// person hasn't named every route endpoint or supplied their coordinates.
struct PageArrangement: Sendable {
    static let skill = "page-composition"
    static func matches(_ text: String) -> Bool {
        ["fit ", "place ", "arrange ", "balance ", "move ", "position ", "reflow "].contains(where: text.hasPrefix)
            && text.contains("legend") && ["locator", "inset", "overview map"].contains(where: text.contains)
    }

    private struct Box: Sendable {
        let x, y, right, bottom: Double
        init?(_ values: [Double]) {
            guard values.count == 4, values[0] < values[2], values[1] < values[3] else { return nil }
            (x, y, right, bottom) = (values[0], values[1], values[2], values[3])
        }
        var area: Double { (right - x) * (bottom - y) }
        func covers(_ b: Self) -> Bool { x <= b.x && y <= b.y && right >= b.right && bottom >= b.bottom }
        func clear(of b: Self) -> Bool {
            right + 4 <= b.x || bottom + 4 <= b.y || b.right + 4 <= x || b.bottom + 4 <= y
        }
        func offset(_ dx: Double, _ dy: Double) -> Self? { Self([x + dx, y + dy, right + dx, bottom + dy]) }
    }

    private var revision: UInt64?
    private var pages: [PageComposition.Page] = []
    private var inspectedSelection = false
    private var activePage: String?
    private var selected: [String] = []
    private var artwork: [JSONValue] = []
    private var frames: [String: PageComposition.Frame] = [:]
    private var bar, legend: JSONValue?
    private var proof: JSONValue?

    mutating func note(_ operation: String, result: JSONValue, at current: UInt64) {
        if revision != current { self = Self(); revision = current }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        switch operation {
        case "page.tree.list":
            pages = (try? decoder.decode([PageComposition.Page].self, from: Data(result.jsonText.utf8))) ?? []
        case "host.selection.get":
            activePage = result["active_page_id"]?.stringValue
            selected = result["selected_art_ids"]?.arrayValue?.compactMap(\.stringValue) ?? []
            inspectedSelection = selected.isEmpty || result["revision"]?.doubleValue == Double(current)
        case "art.tree.list": artwork = result.arrayValue ?? []
        case "art.frame.get":
            if let frame = try? decoder.decode(PageComposition.Frame.self, from: Data(result.jsonText.utf8)) {
                frames[frame.node.id] = frame
            }
        case "page.legend.get": legend = result
        case "page.scale_bar.get": bar = result
        case "page.preflight.run": proof = result
        default: break
        }
    }

    func permits(_ arguments: String, at current: UInt64) -> Bool {
        guard revision == current, inspectedSelection, let bar, let legend, let proof,
              let pageID = activePage ?? (pages.count == 1 ? pages.first?.id : nil),
              let margins = pages.first(where: { $0.id == pageID })?.printable, let printable = Box(margins),
              let scope = proof["request"]?["scope"], scope["type"] == .string("document") || scope["page_id"] == .string(pageID),
              let findings = proof["findings"]?.arrayValue, !findings.contains(where: { $0["code"] == .string("TXT-01") }),
              let primaryID = bar["frame_id"]?.stringValue, let primary = frames[primaryID],
              primary.pageId == pageID, primary.rotationDeg == 0, let mapExtent = Box(primary.extent),
              bar["page_id"] == .string(pageID), bar["crs"] == .string(primary.crs), bar["warning"] == nil,
              (bar["ground_length_m"]?.doubleValue ?? 0) > 0, (bar["length_pt"]?.doubleValue ?? 0) > 0,
              let legendID = legend["node"]?["id"]?.stringValue, legend["frame_id"] == .string(primaryID),
              legend["page_id"] == .string(pageID), legend["warning"] == nil,
              legend["overflow"] == .array([]), (legend["entry_count"]?.doubleValue ?? 0) > 0 else { return false }
        var items: [String: JSONValue] = [:], boxes: [String: Box] = [:]
        for item in artwork where item["page_id"] == .string(pageID) && item["node"]?["visible"] == .bool(true) {
            guard item["parent_id"]?.stringValue == nil, let id = item["node"]?["id"]?.stringValue,
                  let bounds = item["bounds_pt"]?.arrayValue, let box = Box(bounds.compactMap(\.doubleValue)) else { return false }
            items[id] = item["node"]
            boxes[id] = box
        }
        guard items.values.filter({ $0["kind"]?["type"] == .string("legend") }).count == 1,
              items.values.filter({ $0["kind"]?["type"] == .string("scale_bar") }).count == 1 else { return false }
        let frameIDs = items.keys.filter { items[$0]?["kind"]?["type"] == .string("frame") }
        guard frameIDs.count == 2, let locatorID = frameIDs.first(where: { $0 != primaryID }),
              selected.allSatisfy({ items[$0] != nil && $0 != locatorID }),
              let inset = frames[locatorID], inset.pageId == pageID, inset.crs == primary.crs,
              inset.rotationDeg == 0, inset.scaleDenominator > primary.scaleDenominator,
              let overview = Box(inset.extent), overview.covers(mapExtent),
              let main = boxes[primaryID], let locator = boxes[locatorID], locator.area < main.area / 4,
              printable.covers(main), primary.node.kind.clip != .bool(false), inset.node.kind.clip != .bool(false),
              let barID = bar["node"]?["id"]?.stringValue, boxes[barID] != nil, boxes[legendID] != nil,
              let proposal = try? JSONValue.parse(arguments), let steps = proposal["steps"]?.arrayValue else { return false }

        func safe(_ steps: [JSONValue]) -> Bool {
            var final = boxes, moved: Set<String> = []
            for step in steps {
                guard step["operation"] == .string("art.node.set"),
                      let fields = step["arguments"]?.objectValue, Set(fields.keys) == ["art_id", "transform"],
                      let id = fields["art_id"]?.stringValue, [legendID, locatorID].contains(id), moved.insert(id).inserted,
                      items[id]?["locked"] == .bool(false), let old = items[id]?["transform"]?.arrayValue?.compactMap(\.doubleValue),
                      let new = fields["transform"]?.arrayValue?.compactMap(\.doubleValue), new.count == 6, old.count == 6,
                      old.prefix(4) == new.prefix(4), let box = boxes[id]?.offset(new[4] - old[4], new[5] - old[5]) else { return false }
                final[id] = box
            }
            return !moved.isEmpty && [legendID, locatorID].allSatisfy { id in
                guard let box = final[id], printable.covers(box) else { return false }
                return final.allSatisfy { other, adjacent in other == id || box.clear(of: adjacent) }
            }
        }
        return safe(steps) && (proposal["alternative_steps"]?.arrayValue.map(safe) ?? true)
    }
}
