// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// A path node's mode (#861), as the engine names it: how node editing
/// keeps its handles. Board 07's legend draws a corner as a square, a
/// smooth node as a circle and a symmetric one as a diamond.
enum LayoutNodeMode: String, CaseIterable, Identifiable, Sendable {
    case corner, smooth, symmetric
    var id: String { rawValue }

    var title: String {
        switch self {
        case .corner: "Corner"
        case .smooth: "Smooth"
        case .symmetric: "Symmetric"
        }
    }

    var symbol: String {
        switch self {
        case .corner: "square"
        case .smooth: "circle"
        case .symmetric: "diamond"
        }
    }

    var help: String {
        switch self {
        case .corner: "Corner anchor: its handles move independently"
        case .smooth: "Smooth anchor: its handles stay on one line"
        case .symmetric: "Symmetric anchor: its handles stay on one line and equally long"
        }
    }
}

/// Which point of a node a drag moves.
enum LayoutNodePart: String, Sendable {
    case anchor
    case inHandle = "in"
    case outHandle = "out"
}

/// A path as the anchor tool edits it (#861): `Engine.art_path_get`'s
/// `page_nodes`, its nodes in page points through the path's transform,
/// and which subpaths are closed. Nodes are named by their stable ids.
struct LayoutAnchorPath: Equatable, Sendable {
    struct Node: Equatable, Sendable {
        let id: UInt32
        let subpath: Int
        var mode: LayoutNodeMode
        var p: CGPoint
        var inHandle: CGPoint?
        var outHandle: CGPoint?

        /// The part's point: a missing handle sits on its anchor.
        func point(_ part: LayoutNodePart) -> CGPoint {
            switch part {
            case .anchor: p
            case .inHandle: inHandle ?? p
            case .outHandle: outHandle ?? p
            }
        }
    }

    let artID: String
    let name: String
    var nodes: [Node]
    let closed: [Bool]

    private struct Record: Decodable {
        struct ArtNode: Decodable { let id: String; let name: String }
        struct PageNode: Decodable {
            let id: UInt32
            let subpath: Int
            let mode: String
            let p: [Double]
            let `in`: [Double]?
            let out: [Double]?
        }
        let node: ArtNode
        let closed: [Bool]
        let pageNodes: [PageNode]
        private enum CodingKeys: String, CodingKey { case node, closed, pageNodes = "page_nodes" }
    }

    /// A `PathRecord`'s JSON; `nil` when it is not one.
    static func decode(_ json: String) -> LayoutAnchorPath? {
        guard let record = try? JSONDecoder().decode(Record.self, from: Data(json.utf8)) else { return nil }
        func point(_ v: [Double]?) -> CGPoint? {
            guard let v, v.count == 2 else { return nil }
            return CGPoint(x: v[0], y: v[1])
        }
        let nodes = record.pageNodes.compactMap { n -> Node? in
            guard let p = point(n.p) else { return nil }
            return Node(id: n.id, subpath: n.subpath, mode: LayoutNodeMode(rawValue: n.mode) ?? .corner,
                        p: p, inHandle: point(n.in), outHandle: point(n.out))
        }
        return LayoutAnchorPath(artID: record.node.id, name: record.node.name, nodes: nodes, closed: record.closed)
    }

    func node(_ id: UInt32) -> Node? { nodes.first { $0.id == id } }

    /// Subpath `s`'s nodes, in order.
    func subpath(_ s: Int) -> [Node] { nodes.filter { $0.subpath == s } }

    /// Where node `id` is in its subpath: its index, the subpath's node
    /// count and whether it is closed.
    func place(of id: UInt32) -> (index: Int, count: Int, closed: Bool)? {
        guard let node = node(id) else { return nil }
        let run = subpath(node.subpath)
        guard let index = run.firstIndex(where: { $0.id == id }) else { return nil }
        return (index, run.count, closed.indices.contains(node.subpath) && closed[node.subpath])
    }

    /// Whether node `id` is an end of an open subpath: what Join takes.
    func isOpenEnd(_ id: UInt32) -> Bool {
        guard let place = place(of: id), !place.closed else { return false }
        return place.index == 0 || place.index == place.count - 1
    }

    /// Whether a segment starts at node `id`: anywhere but the last node
    /// of an open subpath.
    func hasSegment(after id: UInt32) -> Bool {
        guard let place = place(of: id) else { return false }
        return place.closed || place.index < place.count - 1
    }

    /// Every drawn segment, subpath by subpath, a closed one's closing
    /// segment last: `(from, to)`.
    var segments: [(Node, Node)] {
        var result: [(Node, Node)] = []
        for s in closed.indices {
            let run = subpath(s)
            result += zip(run, run.dropFirst()).map { ($0, $1) }
            if closed[s], run.count > 1, let first = run.first, let last = run.last { result.append((last, first)) }
        }
        return result
    }

    /// This path with `drag` applied, as the overlay previews it: an anchor
    /// carries its handles, a handle keeps its node's mode (smooth turns the
    /// other handle, keeping its length; symmetric mirrors it). The preview
    /// keeps the mode in page space; the engine keeps it in the path's own
    /// space, which is the same for every path without a non-uniform scale
    /// or a shear (every pen-drawn one).
    func previewing(_ drag: LayoutNodeDrag?) -> LayoutAnchorPath {
        guard let drag, drag.isActive, drag.artID == artID,
              let index = nodes.firstIndex(where: { $0.id == drag.nodeID }) else { return self }
        var path = self
        var node = nodes[index]
        let target = drag.target
        func plus(_ a: CGPoint, _ dx: Double, _ dy: Double) -> CGPoint { CGPoint(x: Double(a.x) + dx, y: Double(a.y) + dy) }
        switch drag.part {
        case .anchor:
            let dx = Double(target.x - node.p.x), dy = Double(target.y - node.p.y)
            node.p = target
            node.inHandle = node.inHandle.map { plus($0, dx, dy) }
            node.outHandle = node.outHandle.map { plus($0, dx, dy) }
        case .inHandle, .outHandle:
            let moved: CGPoint? = target == node.p ? nil : target
            var other = drag.part == .inHandle ? node.outHandle : node.inHandle
            switch node.mode {
            case .corner: break
            case .smooth:
                if let h = moved, let o = other {
                    let ux = Double(h.x - node.p.x), uy = Double(h.y - node.p.y), u = hypot(ux, uy)
                    let length = hypot(Double(o.x - node.p.x), Double(o.y - node.p.y))
                    if u > 0 { other = plus(node.p, -ux / u * length, -uy / u * length) }
                }
            case .symmetric:
                other = moved.map { CGPoint(x: 2 * node.p.x - $0.x, y: 2 * node.p.y - $0.y) }
            }
            if drag.part == .inHandle { node.inHandle = moved; node.outHandle = other } else {
                node.outHandle = moved; node.inHandle = other
            }
        }
        path.nodes[index] = node
        return path
    }

    /// The segment and `t` nearest view point `viewPoint` within
    /// `reachView`, by sampling each segment in the view: where a
    /// double-click inserts a node. View geometry only; the engine splits
    /// the curve exactly at that `t`.
    func nearestSegment(toView viewPoint: CGPoint, geometry g: LayoutPageGeometry,
                        reachView: Double) -> (from: UInt32, t: Double)? {
        var best: (from: UInt32, t: Double, distance: Double)?
        let steps = 64
        for (a, b) in segments {
            let points = [a.p, a.outHandle ?? a.p, b.inHandle ?? b.p, b.p].map(g.viewPoint)
            for k in 1..<steps {
                let t = Double(k) / Double(steps)
                let q = Self.cubic(points, t)
                let d = hypot(Double(q.x - viewPoint.x), Double(q.y - viewPoint.y))
                if d <= reachView, d < (best?.distance ?? .infinity) { best = (a.id, t, d) }
            }
        }
        return best.map { ($0.from, $0.t) }
    }

    static func cubic(_ p: [CGPoint], _ t: Double) -> CGPoint {
        let m = 1 - t
        let w = [m * m * m, 3 * m * m * t, 3 * m * t * t, t * t * t]
        return CGPoint(x: zip(w, p).map { $0 * Double($1.x) }.reduce(0, +),
                       y: zip(w, p).map { $0 * Double($1.y) }.reduce(0, +))
    }
}

/// The nodes the anchor tool has selected, on one path.
struct LayoutNodeSelection: Equatable {
    var artID: String?
    var ids: [UInt32] = []
}

/// A press on a node or a handle (#861): previewed by the node overlay,
/// sent as one `art.path_node.move` when the button comes up, and dropped
/// with no engine call by Escape, another tool or another page (VEC-005).
struct LayoutNodeDrag {
    let observation: LayoutGestureOrigin
    let artID: String
    let nodeID: UInt32
    let part: LayoutNodePart
    /// The pointer at the press and the part's point then, page points.
    let start: CGPoint
    let origin: CGPoint
    /// How far the pointer moves before the press is a drag, page points.
    let thresholdPt: Double
    var pointer: CGPoint
    var isActive = false

    /// Where the part goes: its point plus the pointer's travel.
    var target: CGPoint {
        CGPoint(x: origin.x + pointer.x - start.x, y: origin.y + pointer.y - start.y)
    }

    var actionName: String { part == .anchor ? "Move Anchor" : "Move Handle" }
}

/// The anchor tool's side of the workspace model (#861): a press on a
/// node of the selected path selects it and starts a drag of it or of one
/// of its handles, sent as one undo step when the button comes up; the
/// path bar (`LayoutPathBar`) converts, inserts, deletes, splits, joins,
/// closes, opens and reverses, and its fields move the node to typed page
/// coordinates. Every edit is one engine call and one undo step; hit
/// testing of nodes and handles is view geometry and stays here.
extension LayoutWorkspaceModel {
    /// How near a node or a handle a press takes it, in view points
    /// (VEC-003: to be tuned in the running app).
    static let nodeReachView = 7.0

    /// The path the anchor tool edits: the one selected item when it is a
    /// path, read with `Engine.art_path_get` (`art.path.get`) once per
    /// page change. `nil` with no selection, several items or another kind.
    var anchorPath: LayoutAnchorPath? {
        let items = selection.items
        guard items.count == 1, let item = items.first, item.kind == .path else { return nil }
        let key = "\(item.id)#\(document.state.pageGeneration)#\(document.engine.revision())#\(session() ?? "")"
        if let cached = cachedAnchorPath, cached.key == key { return cached.path }
        let path = (try? document.engine.artPathGet(artId: item.id)).flatMap(LayoutAnchorPath.decode)
        cachedAnchorPath = (key, path)
        return path
    }

    /// The selected nodes of `anchorPath` that it still has.
    var selectedNodeIDs: [UInt32] {
        guard let path = anchorPath, nodeSelection.artID == path.artID else { return [] }
        return nodeSelection.ids.filter { path.node($0) != nil }
    }

    /// The one selected node, if exactly one is.
    var selectedNode: LayoutAnchorPath.Node? {
        let ids = selectedNodeIDs
        guard ids.count == 1, let id = ids.first else { return nil }
        return anchorPath?.node(id)
    }

    func selectNodes(_ ids: [UInt32]) {
        nodeSelection = LayoutNodeSelection(artID: anchorPath?.artID, ids: ids)
    }

    /// The node or handle under `viewPoint`: the selected nodes' handles
    /// first, then the anchors, topmost (last) first.
    func nodeHit(atView viewPoint: CGPoint, geometry g: LayoutPageGeometry) -> (LayoutAnchorPath.Node, LayoutNodePart)? {
        guard let path = anchorPath else { return nil }
        func near(_ p: CGPoint?) -> Bool {
            guard let p else { return false }
            let v = g.viewPoint(p)
            return hypot(Double(v.x - viewPoint.x), Double(v.y - viewPoint.y)) <= Self.nodeReachView
        }
        for id in selectedNodeIDs.reversed() {
            guard let node = path.node(id) else { continue }
            if near(node.outHandle) { return (node, .outHandle) }
            if near(node.inHandle) { return (node, .inHandle) }
        }
        return path.nodes.reversed().first { near($0.p) }.map { ($0, .anchor) }
    }

    // MARK: Gestures

    /// A press: on a handle of a selected node, a handle drag; on an
    /// anchor, it selects the node (Shift adds or removes it) and starts an
    /// anchor drag; elsewhere it selects the path under the pointer, or
    /// nothing, as Select does. Nothing reaches the engine until `anchorUp`.
    func anchorDown(at viewPoint: CGPoint, shift: Bool) {
        nodeDrag = nil
        guard let observation = gestureOrigin(), let geometry = pageGeometry else {
            refuse("The page changed. Move the anchor after the layout refreshes.")
            return
        }
        let point = geometry.pagePoint(viewPoint)
        if let path = anchorPath, let hit = nodeHit(atView: viewPoint, geometry: geometry) {
            let (node, part) = hit
            if part == .anchor {
                var ids = selectedNodeIDs
                if shift {
                    if let at = ids.firstIndex(of: node.id) { ids.remove(at: at) } else { ids.append(node.id) }
                    selectNodes(ids)
                    return
                }
                if !ids.contains(node.id) { selectNodes([node.id]) }
            }
            nodeDrag = LayoutNodeDrag(observation: observation, artID: path.artID, nodeID: node.id, part: part, start: point,
                                      origin: node.point(part), thresholdPt: Self.dragThresholdView / geometry.scale,
                                      pointer: point)
            return
        }
        nodeSelection = LayoutNodeSelection()
        select(at: point, extend: false, tolerancePt: Self.hitToleranceView / geometry.scale)
    }

    /// The pointer moved with the button down: past the drag threshold the
    /// overlay previews the move (on a 45° ray from the press with Shift).
    func anchorDragged(to viewPoint: CGPoint, shift: Bool) {
        guard var drag = nodeDrag, let geometry = pageGeometry else { return }
        let point = geometry.pagePoint(viewPoint)
        drag.pointer = shift ? LayoutPenDraft.shiftConstrained(point, from: drag.start) : point
        if !drag.isActive {
            guard hypot(Double(point.x - drag.start.x), Double(point.y - drag.start.y)) >= drag.thresholdPt else { return }
            drag.isActive = true
        }
        nodeDrag = drag
    }

    /// The button came up: a drag sends its one `art.path_node.move`.
    func anchorUp() { commitNodeDrag() }

    /// Send the running drag as one undo step named "Move Anchor" or "Move
    /// Handle". Nothing is sent for a press that did not move, or when the
    /// path is no longer the one edited (another page, an undo that
    /// removed it). `false` when the engine refused it (`errorMessage`).
    @discardableResult
    func commitNodeDrag() -> Bool {
        guard let drag = nodeDrag else { return true }
        nodeDrag = nil
        guard drag.isActive, let path = anchorPath, path.artID == drag.artID, path.node(drag.nodeID) != nil else {
            return true
        }
        let target = drag.target
        guard target != drag.origin else { return true }
        return moveObservedNode(.init(artId: drag.artID, nodeId: drag.nodeID, part: drag.part.rawValue,
                                      xPt: Double(target.x), yPt: Double(target.y)),
                                observation: drag.observation, actionName: drag.actionName)
    }

    /// Drop the running drag; nothing was sent. `true` when there was one.
    @discardableResult
    func cancelNodeDrag() -> Bool {
        guard nodeDrag != nil else { return false }
        nodeDrag = nil
        return true
    }

    /// Escape with the anchor tool: drops a drag, else the node selection.
    /// `false` when there was neither, so Escape goes on to the selection.
    func anchorEscape() -> Bool {
        if cancelNodeDrag() { return true }
        guard tool == .anchor, !selectedNodeIDs.isEmpty else { return false }
        nodeSelection = LayoutNodeSelection()
        return true
    }

    /// A double-click on the edited path's outline inserts a node there
    /// ("Add Anchor") and selects it. `false` off the outline.
    func insertNode(atView viewPoint: CGPoint) -> Bool {
        guard let path = anchorPath, let geometry = pageGeometry,
              let nearest = path.nearestSegment(toView: viewPoint, geometry: geometry,
                                                reachView: Self.nodeReachView) else { return false }
        return insertNode(after: nearest.from, t: nearest.t)
    }

    // MARK: Path bar edits, one undo step each

    /// Set the selected node's mode, "Convert to <Mode>".
    @discardableResult
    func setNodeMode(_ mode: LayoutNodeMode) -> Bool {
        guard let path = anchorPath, let node = selectedNode else { return false }
        return nodeEdit("Convert to \(mode.title)") { engine in
            try engine.artPathNodeSetMode(artId: path.artID, nodeId: node.id, mode: mode.rawValue)
        }
    }

    /// Insert a node halfway along the segment after the selected node, or
    /// at `t` after node `from`, "Add Anchor"; the new node is selected.
    @discardableResult
    func insertNode(after from: UInt32? = nil, t: Double = 0.5) -> Bool {
        guard let path = anchorPath, let from = from ?? selectedNode?.id, path.hasSegment(after: from) else { return false }
        var added: UInt32?
        let done = nodeEdit("Add Anchor") { engine in
            added = try engine.artPathNodeInsert(artId: path.artID, nodeId: from, t: t)
            return true
        }
        if done, let added { selectNodes([added]) }
        return done
    }

    /// Delete the selected node, "Delete Anchor". `true` whenever the
    /// anchor tool has a node selected or a node press in progress, so
    /// Delete never removes the path under them: during a press it does
    /// nothing, and with several nodes selected it refuses (in
    /// `errorMessage`). `false` with no node selected, so Delete goes on to
    /// the selection.
    @discardableResult
    func deleteNode() -> Bool {
        guard tool == .anchor, nodeDrag != nil || !selectedNodeIDs.isEmpty else { return false }
        guard nodeDrag == nil, let path = anchorPath else { return true }
        guard let node = selectedNode else {
            refuse("Delete removes one anchor at a time: select a single anchor to delete it.")
            return true
        }
        let done = nodeEdit("Delete Anchor") { engine in
            try engine.artPathNodeDelete(artId: path.artID, nodeId: node.id)
        }
        if done { selectNodes([]) }
        return true
    }

    /// Split the path at the selected node, "Split Path".
    @discardableResult
    func splitAtNode() -> Bool {
        guard let path = anchorPath, let node = selectedNode else { return false }
        return nodeEdit("Split Path") { engine in
            _ = try engine.artPathSplit(artId: path.artID, nodeId: node.id)
            return true
        }
    }

    /// Join the two selected end nodes, "Join Path".
    @discardableResult
    func joinNodes() -> Bool {
        let ids = selectedNodeIDs
        guard let path = anchorPath, ids.count == 2 else { return false }
        let done = nodeEdit("Join Path") { engine in
            try engine.artPathJoin(artId: path.artID, nodeId: ids[0], otherNodeId: ids[1])
        }
        if done { selectNodes([ids[0]]) }
        return done
    }

    /// Close the selected node's open subpath ("Close Path") or open its
    /// closed one ("Open Path").
    @discardableResult
    func toggleSubpathClosed() -> Bool {
        guard let path = anchorPath, let node = selectedNode, let place = path.place(of: node.id) else { return false }
        if place.closed {
            return nodeEdit("Open Path") { try $0.artPathOpen(artId: path.artID, nodeId: node.id) }
        }
        return nodeEdit("Close Path") { try $0.artPathClose(artId: path.artID, nodeId: node.id) }
    }

    /// Reverse the selected node's subpath, or every subpath with no node
    /// selected, "Reverse Path Direction".
    @discardableResult
    func reversePath() -> Bool {
        guard let path = anchorPath else { return false }
        let node = selectedNode?.id
        return nodeEdit("Reverse Path Direction") { engine in
            try engine.artPathReverse(artId: path.artID, nodeId: node)
        }
    }

    /// The path bar's X or Y field: the selected node's anchor to a typed
    /// page coordinate in `unit`, "Move Anchor". `false` when the text is
    /// not a length (`errorMessage` says why) or the engine refused it.
    @discardableResult
    func commitNodeCoordinate(_ text: String, vertical: Bool, observed: LayoutGestureOrigin? = nil,
                              part: LayoutNodePart = .anchor) -> Bool {
        let name = switch part {
        case .anchor: "anchor"
        case .inHandle: "incoming handle"
        case .outHandle: "outgoing handle"
        }
        guard let observation = observed ?? gestureOrigin(),
              let path = anchorPath, let node = selectedNode,
              part != .inHandle || node.inHandle != nil, part != .outHandle || node.outHandle != nil,
              let value = length(text, title: "the " + name + (vertical ? " Y" : " X")) else { return false }
        return moveObservedNode(.init(artId: path.artID, nodeId: node.id, part: part.rawValue,
                                      xPt: vertical ? nil : value, yPt: vertical ? value : nil),
                                observation: observation, actionName: part == .anchor ? "Move Anchor" : "Move Handle")
    }

    private func moveObservedNode(_ movement: NativePathNodeMove, observation: LayoutGestureOrigin,
                                  actionName: String) -> Bool {
        guard selectedPage?.id == observation.pageID else {
            refuse("The selected page changed. Select the anchor again.")
            return false
        }
        var refused = false
        document.performScopedEngineEdit(actionName, expectedHistory: observation.history, onError: {
            refused = true
            self.fail($0)
        }) { engine, admission in
            try engine.artPathNodeMoveNative(admission: admission, expectedRevision: observation.revision, movement: movement)
        }
        if !refused { clearError() }
        return !refused
    }

    /// What the node overlay draws on a page placed by `geometry`: the
    /// edited path, with the running drag's preview.
    func nodeDrawing(_ geometry: LayoutPageGeometry) -> LayoutNodeDrawing {
        guard tool == .anchor, let path = anchorPath else { return LayoutNodeDrawing() }
        var selected = Set(selectedNodeIDs)
        if let drag = nodeDrag, drag.isActive { selected.insert(drag.nodeID) }
        return LayoutNodeDrawing.make(path: path.previewing(nodeDrag), selected: selected, geometry: geometry)
    }

    private func nodeEdit(_ actionName: String, _ edit: (Engine) throws -> Bool) -> Bool {
        var refused = false
        document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }, edit)
        if !refused { clearError() }
        return !refused
    }
}
