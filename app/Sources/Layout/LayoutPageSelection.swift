// Better Cartography — proprietary, see app/LICENSE.
import CoreGraphics
import Foundation

/// One artwork node of a page as `Engine.art_list` reports it (`ArtRecord`,
/// `schemas/art.schema.json`): what the Layout canvas selects, moves and
/// resizes (#849). `boundsPt` is the record's exact page box (strokes
/// excluded; a text's shaped glyph box), the box the engine scales and
/// aligns about, in page points from the trim box's top left, y down.
struct LayoutArtItem: Decodable, Equatable, Sendable {
    let id: String
    let name: String
    let visible: Bool
    let locked: Bool
    /// Zero-based position among its siblings, bottom first: the page's
    /// items, or the children of its group (#855).
    let index: Int
    /// The group it is in; `nil` at the page's top level (#855).
    var parentID: String?
    var symbolID: String?
    var shape: LayoutShape?
    var graphicStyle: String?
    var textFollowsPath = false
    var canClip = false
    var canMask = false
    var canCompound = false
    var canBoolean = false
    var clipID: String?
    var groupMask: LayoutGroupMask?
    /// `[a, b, c, d, e, f]`, child to page (ADR 0015).
    let transform: [Double]
    /// `[min_x, min_y, max_x, max_y]`.
    let boundsPt: [Double]
    /// The node's kind (`node.kind.type`), for the Items on This Page list
    /// and the frame inspector (#847).
    var kind: LayoutArtKind = .other

    /// What a click, the marquee and Select All may take: shown and not
    /// locked (the engine's hit test skips the same nodes).
    var isSelectable: Bool { visible && !locked }

    var bounds: CGRect {
        guard boundsPt.count == 4 else { return .null }
        return CGRect(x: boundsPt[0], y: boundsPt[1], width: boundsPt[2] - boundsPt[0], height: boundsPt[3] - boundsPt[1])
    }

    private enum CodingKeys: String, CodingKey {
        case index, node, boundsPt = "bounds_pt", parentID = "parent_id"
        case canClip = "can_clip", canMask = "can_mask", canCompound = "can_compound", canBoolean = "can_boolean"
    }
    private enum NodeKeys: String, CodingKey { case id, name, visible, locked, transform, kind, graphicStyle = "graphic_style" }
    private enum KindKeys: String, CodingKey { case type, symbol, frame, clip, mask }

    init(id: String, name: String, visible: Bool = true, locked: Bool = false, index: Int = 0,
         transform: [Double] = [1, 0, 0, 1, 0, 0], boundsPt: [Double], kind: LayoutArtKind = .other,
         parentID: String? = nil) {
        self.id = id; self.name = name; self.visible = visible; self.locked = locked; self.parentID = parentID
        self.index = index; self.transform = transform; self.boundsPt = boundsPt; self.kind = kind
    }

    init(from decoder: any Decoder) throws {
        let record = try decoder.container(keyedBy: CodingKeys.self)
        let node = try record.nestedContainer(keyedBy: NodeKeys.self, forKey: .node)
        id = try node.decode(String.self, forKey: .id)
        name = try node.decode(String.self, forKey: .name)
        visible = try node.decode(Bool.self, forKey: .visible)
        locked = try node.decode(Bool.self, forKey: .locked)
        transform = try node.decode([Double].self, forKey: .transform)
        index = try record.decode(Int.self, forKey: .index)
        boundsPt = try record.decode([Double].self, forKey: .boundsPt)
        parentID = try record.decodeIfPresent(String.self, forKey: .parentID)
        canClip = try record.decodeIfPresent(Bool.self, forKey: .canClip) ?? false
        canMask = try record.decodeIfPresent(Bool.self, forKey: .canMask) ?? false
        canCompound = try record.decodeIfPresent(Bool.self, forKey: .canCompound) ?? false
        canBoolean = try record.decodeIfPresent(Bool.self, forKey: .canBoolean) ?? false
        graphicStyle = try node.decodeIfPresent(String.self, forKey: .graphicStyle)
        let details = try? node.nestedContainer(keyedBy: KindKeys.self, forKey: .kind)
        symbolID = try details?.decodeIfPresent(String.self, forKey: .symbol)
        let type = try? details?.decode(String.self, forKey: .type)
        kind = type.flatMap(LayoutArtKind.init(rawValue:)) ?? .other
        if kind == .group {
            clipID = try details?.decodeIfPresent(String.self, forKey: .clip)
            groupMask = try details?.decodeIfPresent(LayoutGroupMask.self, forKey: .mask)
        }
        if kind == .text, let frame = try? details?.nestedContainer(keyedBy: KindKeys.self, forKey: .frame) {
            textFollowsPath = (try? frame.decode(String.self, forKey: .type)) == "on_path"
        }
        if kind.isShape { shape = try? node.decode(LayoutShape.self, forKey: .kind) }
    }

    /// The engine's JSON array of records; empty when it cannot be read.
    static func decodeList(_ json: String) -> [LayoutArtItem] {
        (try? JSONDecoder().decode([LayoutArtItem].self, from: Data(json.utf8))) ?? []
    }
}

/// `Engine.art_hit`'s `ArtHits`: the nodes a page point hits, topmost first.
struct LayoutArtHits: Decodable, Sendable {
    struct Hit: Decodable, Sendable {
        let artId: String
        let part: String
        enum CodingKeys: String, CodingKey { case artId = "art_id", part }
    }
    let hits: [Hit]

    static func decode(_ json: String) -> LayoutArtHits? {
        try? JSONDecoder().decode(LayoutArtHits.self, from: Data(json.utf8))
    }
}

/// The eight handles of a selection's bounds, clockwise from the top left.
enum LayoutHandle: CaseIterable, Equatable, Sendable {
    case topLeft, top, topRight, right, bottomRight, bottom, bottomLeft, left

    /// Where on the bounds, as fractions of its width and height.
    var unit: (x: Double, y: Double) {
        switch self {
        case .topLeft: (0, 0)
        case .top: (0.5, 0)
        case .topRight: (1, 0)
        case .right: (1, 0.5)
        case .bottomRight: (1, 1)
        case .bottom: (0.5, 1)
        case .bottomLeft: (0, 1)
        case .left: (0, 0.5)
        }
    }

    /// The handle a resize keeps in place.
    var opposite: LayoutHandle {
        switch self {
        case .topLeft: .bottomRight
        case .top: .bottom
        case .topRight: .bottomLeft
        case .right: .left
        case .bottomRight: .topLeft
        case .bottom: .top
        case .bottomLeft: .topRight
        case .left: .right
        }
    }

    /// A corner scales both axes; an edge handle only its own.
    var scalesX: Bool { unit.x != 0.5 }
    var scalesY: Bool { unit.y != 0.5 }

    func point(in rect: CGRect) -> CGPoint {
        CGPoint(x: Double(rect.minX) + unit.x * Double(rect.width), y: Double(rect.minY) + unit.y * Double(rect.height))
    }

    /// "top left", for VoiceOver and tests.
    var title: String {
        switch self {
        case .topLeft: "top left"
        case .top: "top"
        case .topRight: "top right"
        case .right: "right"
        case .bottomRight: "bottom right"
        case .bottom: "bottom"
        case .bottomLeft: "bottom left"
        case .left: "left"
        }
    }
}

/// The page items selected on the Layout canvas (#849), read from the ids
/// the document holds (`DocumentState.selectedArtIDs`, pushed to the engine
/// as host context) and the page's records. Pure: the engine owns the
/// nodes, so this never edits anything.
struct LayoutPageSelection: Equatable, Sendable {
    /// The selected ids, as the document holds them.
    let ids: [String]
    /// The selected items on the page, in stacking order (bottom first).
    let items: [LayoutArtItem]

    init(ids: [String], page items: [LayoutArtItem]) {
        self.ids = ids
        let selected = Set(ids)
        self.items = items.filter { selected.contains($0.id) }
    }

    var isEmpty: Bool { items.isEmpty }

    /// The union of the items' `bounds_pt`: the box handles are drawn on
    /// and a resize scales, the engine's default origin's box too. `nil`
    /// without a selection.
    var bounds: CGRect? { Self.union(items) }

    static func union(_ items: [LayoutArtItem]) -> CGRect? {
        let boxes = items.map(\.boundsPt).filter { $0.count == 4 && $0.allSatisfy(\.isFinite) }
        guard let first = boxes.first else { return nil }
        var b = first
        for box in boxes.dropFirst() {
            b = [min(b[0], box[0]), min(b[1], box[1]), max(b[2], box[2]), max(b[3], box[3])]
        }
        return CGRect(x: b[0], y: b[1], width: b[2] - b[0], height: b[3] - b[1])
    }

    /// The selectable items a marquee of `rect` (page points) takes: those
    /// whose bounds meet it, edges included, so a horizontal rule (a box
    /// with no height) is taken too.
    static func marquee(_ rect: CGRect, items: [LayoutArtItem]) -> [String] {
        let r = rect.standardized
        return items.filter { item in
            guard item.isSelectable, item.boundsPt.count == 4 else { return false }
            let b = item.boundsPt
            return b[0] <= Double(r.maxX) && Double(r.minX) <= b[2] && b[1] <= Double(r.maxY) && Double(r.minY) <= b[3]
        }.map(\.id)
    }

    /// VoiceOver's words for the selection: "Rectangle 1 selected, x 20,
    /// y 30, 50 × 30 mm"; "2 items selected: Rectangle 1, Path 1, …";
    /// "no selection".
    func spokenSummary(unit: LayoutLengthUnit) -> String {
        guard let bounds else { return "no selection" }
        let names = items.map { $0.name.isEmpty ? "unnamed item" : $0.name }
        let who = names.count == 1 ? "\(names[0]) selected" : "\(names.count) items selected: \(names.joined(separator: ", "))"
        let x = unit.format(Double(bounds.minX)), y = unit.format(Double(bounds.minY))
        let w = unit.format(Double(bounds.width)), h = unit.format(Double(bounds.height))
        return "\(who), x \(x), y \(y), \(w) × \(h) \(unit.symbol)"
    }
}

/// A pointer gesture on the page (#849), in page points. Nothing reaches
/// the engine while it runs: the overlay draws `preview` (the moved or
/// scaled outline) or `marquee`, and the gesture's end sends one
/// `art_transform` (`moveDelta` or `scale`) or sets the selection. Escape
/// drops it with no engine call.
struct LayoutDrag: Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case move
        case resize(LayoutHandle)
        /// `base`: the selection a Shift-marquee adds to.
        case marquee(base: [String])
    }

    let kind: Kind
    /// Where the pointer went down and where it is now.
    let start: CGPoint
    private(set) var current: CGPoint
    /// The selection's bounds when the gesture began; `nil` for a marquee
    /// over nothing selected.
    let bounds: CGRect?
    /// Shift: a move keeps to one axis; a resize keeps the aspect ratio.
    private(set) var constrained = false
    /// Whether the pointer has left the threshold: a click that does not
    /// move is no drag.
    private(set) var isActive = false
    /// How far the pointer moves before a drag starts, in page points (a
    /// few view points over the zoom).
    let threshold: Double

    /// The smallest size a resize leaves along a scaled axis, in page points.
    static let minimumSizePt = 1.0

    init(kind: Kind, start: CGPoint, bounds: CGRect?, threshold: Double) {
        self.kind = kind
        self.start = start
        current = start
        self.bounds = bounds
        self.threshold = threshold
    }

    mutating func update(to point: CGPoint, constrained: Bool) {
        current = point
        self.constrained = constrained
        if !isActive, hypot(Double(point.x - start.x), Double(point.y - start.y)) > threshold { isActive = true }
    }

    /// A move's translation; along the larger axis only when constrained.
    var moveDelta: CGSize {
        guard isActive else { return .zero }
        var dx = Double(current.x - start.x), dy = Double(current.y - start.y)
        if constrained { if abs(dx) >= abs(dy) { dy = 0 } else { dx = 0 } }
        return CGSize(width: dx, height: dy)
    }

    /// A resize's factors and the page point it keeps in place (the
    /// opposite handle). Factors are positive and leave at least
    /// `minimumSizePt` along a scaled axis (never larger than it was when
    /// it was smaller); an axis with no extent keeps 1. Constrained, the
    /// two factors are equal: for a corner the one further from 1 (the
    /// axis the pointer moved more), for an edge the dragged axis's.
    var scale: (sx: Double, sy: Double, origin: CGPoint)? {
        guard isActive, case let .resize(handle) = kind, let bounds else { return nil }
        let anchor = handle.opposite.point(in: bounds), grabbed = handle.point(in: bounds)
        let dx = Double(current.x - start.x), dy = Double(current.y - start.y)
        func factor(_ scales: Bool, _ from: Double, _ to: Double, _ extent: Double, _ delta: Double) -> Double? {
            guard scales, extent > 0 else { return nil }
            let raw = (to + delta - from) / (to - from)
            let floor = min(1, Self.minimumSizePt / extent)
            return raw.isFinite ? max(raw, floor) : 1
        }
        let fx = factor(handle.scalesX, Double(anchor.x), Double(grabbed.x), Double(bounds.width), dx)
        let fy = factor(handle.scalesY, Double(anchor.y), Double(grabbed.y), Double(bounds.height), dy)
        var sx = fx ?? 1, sy = fy ?? 1
        if constrained {
            let s: Double = switch (fx, fy) {
            case let (x?, y?): abs(log(x)) >= abs(log(y)) ? x : y
            case let (x?, nil): x
            case let (nil, y?): y
            case (nil, nil): 1
            }
            sx = s; sy = s
        }
        return (sx, sy, anchor)
    }

    /// The selection's bounds as the gesture would leave them.
    var preview: CGRect? {
        guard let bounds, isActive else { return nil }
        switch kind {
        case .move:
            return bounds.offsetBy(dx: moveDelta.width, dy: moveDelta.height)
        case .resize:
            guard let (sx, sy, o) = scale else { return nil }
            return CGRect(x: Double(o.x) + (Double(bounds.minX) - Double(o.x)) * sx,
                          y: Double(o.y) + (Double(bounds.minY) - Double(o.y)) * sy,
                          width: Double(bounds.width) * sx, height: Double(bounds.height) * sy)
        case .marquee:
            return nil
        }
    }

    /// The marquee's rectangle, while one is dragged.
    var marquee: CGRect? {
        guard case .marquee = kind, isActive else { return nil }
        return CGRect(x: min(start.x, current.x), y: min(start.y, current.y),
                      width: abs(current.x - start.x), height: abs(current.y - start.y))
    }
}

/// An artwork node's kind as the engine names it (`ArtKind`'s `type`), with
/// the symbol the Items on This Page list shows (#847, board 19).
enum LayoutArtKind: String, Sendable {
    case rect, ellipse, polygon, star, line, path, text, frame, group, image, legend
    var isShape: Bool { LayoutTool(rawValue: rawValue)?.isShape == true }
    case scaleBar = "scale_bar", northArrow = "north_arrow"
    case terrainFrame = "terrain_frame"
    case symbolInstance = "symbol_instance"
    /// A kind this build does not know yet (a later engine's).
    case other

    var symbol: String {
        switch self {
        case .rect: "rectangle"
        case .ellipse: "oval"
        case .polygon: "hexagon"
        case .star: "star"
        case .line: "line.diagonal"
        case .path: "scribble"
        case .text: "textformat"
        case .frame: "map"
        case .terrainFrame: "mountain.2"
        case .group: "folder"
        case .image: "photo"
        case .legend: "list.bullet.rectangle"
        case .scaleBar: "ruler"
        case .northArrow: "location.north"
        case .symbolInstance: "square.stack.3d.up"
        case .other: "square.dashed"
        }
    }

    /// "map frame", for VoiceOver.
    var noun: String {
        switch self {
        case .rect: "rectangle"
        case .ellipse, .polygon, .star, .line: rawValue
        case .path: "path"
        case .text: "text"
        case .frame: "map frame"
        case .terrainFrame: "terrain frame"
        case .group: "group"
        case .image: "image"
        case .legend: "legend"
        case .scaleBar: "scale bar"
        case .northArrow: "north arrow"
        case .symbolInstance: "symbol instance"
        case .other: "item"
        }
    }
}
