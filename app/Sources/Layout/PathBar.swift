// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The path bar over the Layout canvas while the anchor tool is chosen
/// (#861), ported from the native concept's `VectorBar` and
/// `AnchorReadout` (board 07, callouts 2 and 3; VEC-003, VEC-005): the
/// selected node's mode (Corner, Smooth, Symmetric), Add and Delete
/// Anchor, Reverse Path Direction, Split, Join and Close or Open, and
/// under it the selected anchor's place and its page x and y in the
/// workspace's unit. Each button and field is one engine call and one undo
/// step. The concept's snapping, source geometry and Assist are not here
/// (#869, M5-68).
@MainActor
struct LayoutPathBar: View {
    let model: LayoutWorkspaceModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let path = model.anchorPath {
                bar(path)
                LayoutAnchorReadout(model: model, path: path)
            } else {
                Label("Select a path to edit its anchors", systemImage: "cursorarrow.and.square.on.square.dashed")
                    .font(.callout)
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .cartoFloatingSurface(in: Capsule())
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Path")
    }

    private func bar(_ path: LayoutAnchorPath) -> some View {
        let node = model.selectedNode
        let place = node.flatMap { path.place(of: $0.id) }
        let ids = model.selectedNodeIDs
        let joinable = ids.count == 2 && ids.allSatisfy(path.isOpenEnd)
        return HStack(spacing: 2) {
            ForEach(LayoutNodeMode.allCases) { mode in
                barButton(mode.symbol, "\(mode.title) Anchor", help: mode.help,
                          active: node?.mode == mode, disabled: node == nil) { model.setNodeMode(mode) }
            }
            divider
            barButton("plus.circle", "Add Anchor",
                      help: "Add an anchor halfway along the segment after the selected one (or double-click the path)",
                      disabled: node.map { !path.hasSegment(after: $0.id) } ?? true) { model.insertNode() }
            barButton("minus.circle", "Delete Anchor", help: "Delete the selected anchor (Delete)",
                      disabled: (place?.count ?? 0) <= 2) { model.deleteNode() }
            barButton("arrow.left.arrow.right", "Reverse Path Direction",
                      help: "Reverse the selected anchor's subpath, or the whole path") { model.reversePath() }
            divider
            barButton("scissors", "Split Path", help: "Split the path at the selected anchor",
                      disabled: node.map { path.isOpenEnd($0.id) } ?? true) { model.splitAtNode() }
            barButton("link", "Join Path", help: "Join the two selected end anchors (Shift-click the second)",
                      disabled: !joinable) { model.joinNodes() }
            let closed = place?.closed ?? false
            barButton(closed ? "line.diagonal" : "lasso", closed ? "Open Path" : "Close Path",
                      help: closed ? "Open the selected anchor's closed subpath" : "Close the selected anchor's open subpath",
                      disabled: node == nil) { model.toggleSubpathClosed() }
        }
        .padding(.horizontal, 8)
        .frame(height: 40)
        .cartoFloatingSurface(in: Capsule())
    }

    private var divider: some View {
        Divider().frame(height: 20).padding(.horizontal, 4)
    }

    private func barButton(_ symbol: String, _ title: String, help: String, active: Bool = false,
                           disabled: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .symbolRenderingMode(.monochrome)
                .font(.system(size: 14, weight: .medium))
                .frame(width: 30, height: 28)
                .background(active ? AnyShapeStyle(.tint.opacity(0.22)) : AnyShapeStyle(.clear),
                            in: RoundedRectangle(cornerRadius: 8))
                .foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.primary))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.35 : 1)
        .help(help)
        .accessibilityLabel(title)
        .accessibilityAddTraits(active ? .isSelected : [])
    }
}

/// The readout under the path bar (board 07, callout 3): "Anchor 2 of 5 ·
/// Smooth" and the anchor's x and y on the page in the workspace's unit,
/// each a field that moves it as one undo step; a hint without a node.
@MainActor
struct LayoutAnchorReadout: View {
    let model: LayoutWorkspaceModel
    let path: LayoutAnchorPath

    var body: some View {
        HStack(spacing: 8) {
            if let node = model.selectedNode, let place = path.place(of: node.id) {
                Image(systemName: node.mode.symbol).accessibilityHidden(true)
                Text("Anchor \(place.index + 1) of \(place.count) · \(node.mode.title)")
                coordinate("x", Double(node.p.x), vertical: false)
                coordinate("y", Double(node.p.y), vertical: true)
            } else {
                Image(systemName: "hand.point.up.left").accessibilityHidden(true)
                Text(model.selectedNodeIDs.count > 1
                     ? "\(model.selectedNodeIDs.count) anchors selected"
                     : "Click an anchor to edit it · drag handles to shape the curve · double-click the path to add one")
                    .foregroundStyle(.secondary)
            }
        }
        .font(.caption)
        .padding(.horizontal, 12).padding(.vertical, 6)
        .cartoFloatingSurface(in: Capsule())
        .accessibilityElement(children: .contain)
    }

    private func coordinate(_ axis: String, _ points: Double, vertical: Bool) -> some View {
        let observation = model.gestureOrigin()
        let nodeID = model.selectedNode?.id
        let sessionKey = observation.map {
            "\($0.history.incarnationId())/\($0.revision)/\($0.pageID)/\(path.artID)/\(String(describing: nodeID))/\(model.unit.symbol)"
        }
        return HStack(spacing: 4) {
            Text(axis.uppercased()).foregroundStyle(.secondary).accessibilityHidden(true)
            LayoutCommitField(text: model.unit.format(points),
                              accessibilityName: "Anchor \(axis) in \(model.unit.spokenName)",
                              commit: { draft in
                                  guard let observation, let nodeID, model.anchorPath?.artID == path.artID,
                                        model.selectedNode?.id == nodeID else { return false }
                                  return model.commitNodeCoordinate(draft, vertical: vertical, observed: observation)
                              }, retainRejectedDraft: true, session: { sessionKey })
                .frame(width: 72)
            Text(model.unit.symbol).foregroundStyle(.secondary).accessibilityHidden(true)
        }
    }
}
