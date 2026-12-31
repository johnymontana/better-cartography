// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import CartoEngine

/// Screen points, measured from the upper left of the actual Metal view.
/// Moving the palette never changes the fitted extent or starts another render.
enum BoardRailPlacement: Equatable {
    case leading, trailing, docked
    static let width: CGFloat = 48
    static let height: CGFloat = 128

    func frame(in size: CGSize) -> CGRect? {
        guard self != .docked else { return nil }
        let x = self == .leading ? 16 : size.width - 16 - Self.width
        return CGRect(x: x, y: floor((size.height - Self.height) / 2), width: Self.width, height: Self.height)
    }

    static func resolve(in size: CGSize, avoiding targets: [CGRect]) -> Self {
        guard size.width >= 480, size.height >= height + 72 else { return .docked }
        for edge in [Self.leading, .trailing] {
            guard let frame = edge.frame(in: size) else { continue }
            if !targets.contains(where: { $0.intersects(frame.insetBy(dx: -14, dy: -14)) }) { return edge }
        }
        return .docked
    }
}

enum BoardTool: String, CaseIterable, Hashable {
    case pan = "Pan", labels = "Labels", anchors = "Edit Anchors"

    var symbol: String {
        switch self {
        case .pan: "hand.raised"
        case .labels: "textformat"
        case .anchors: "point.topleft.down.to.point.bottomright.curvepath"
        }
    }
    var hint: String {
        switch self {
        case .pan: "Pan the map (H). Option-click to inspect a feature."
        case .labels: "Find a name (L, then F) or cycle with [ and ]. Return edits placement. Shift snaps 15°."
        case .anchors: "Edit the drawing without moving source geometry (A)"
        }
    }
}

@MainActor @Observable
final class BoardPresentation {
    let labels = LabelPanel()
    var light: TerrainEditorController?
    @ObservationIgnored var showLight: (String?) -> Void = { _ in }
    @ObservationIgnored weak var lightWidth: NSLayoutConstraint?
    @ObservationIgnored weak var lightHost: NSView?
    var active = false
    var tool = BoardTool.pan
    var placement = BoardRailPlacement.leading
    @ObservationIgnored weak var rail: NSView?
    @ObservationIgnored weak var header: NSView?
    @ObservationIgnored weak var headerHeight: NSLayoutConstraint?
    @ObservationIgnored var labelBounds: CGRect?
    @ObservationIgnored var choose: (BoardTool) -> Void = { _ in }
    @ObservationIgnored var drawOnPage: () -> Void = {}
    var layoutAvailable = false
    @ObservationIgnored var viewScale: (Double) -> Void = { _ in }
    @ObservationIgnored var locate: () -> Void = {}
    @ObservationIgnored var focus: () -> Void = {}

    func update(_ size: CGSize, selection: CGRect?, probe: CGRect?) {
        guard active else { rail?.isHidden = true; labels.host?.isHidden = true; return }
        let targets = [selection, probe, labelBounds].compactMap { $0 }
        let next: BoardRailPlacement = tool == .anchors ? .docked : .resolve(in: size, avoiding: targets)
        if placement != next { placement = next }
        labels.layout(in: size, target: tool == .labels ? labelBounds : nil, rail: next.frame(in: size))
        guard let rect = next.frame(in: size) else { rail?.isHidden = true; return }
        // The rail is vertically centered, independent of the view's flip.
        rail?.frame = rect
        rail?.isHidden = false
    }
}

/// Only circular tools consume clicks. Transparent corners, padding and
/// the two gaps remain part of the canvas for pan, pick and scroll.
final class BoardRailHost: NSHostingView<BoardTools> {
    override func hitTest(_ point: NSPoint) -> NSView? {
        let p = convert(point, from: superview)
        guard [24.0, 64.0, 104.0].contains(where: { hypot(p.x - 24, p.y - $0) <= 18 }) else { return nil }
        return super.hitTest(point)
    }
}

struct BoardTools: View {
    let board: BoardPresentation
    let document: MapDocument
    let vertical: Bool
    @Environment(\.accessibilityReduceTransparency) private var opaque

    var body: some View {
        let stack = vertical ? AnyLayout(VStackLayout(spacing: 4)) : AnyLayout(HStackLayout(spacing: 4))
        stack {
            ForEach(BoardTool.allCases, id: \.self) { item in
                let selected = board.tool == item
                Button { board.choose(item) } label: {
                    Image(systemName: item.symbol)
                        .font(.system(size: 16, weight: selected ? .semibold : .regular))
                        .foregroundStyle(selected ? Color.white : Color.primary)
                        .frame(width: 36, height: 36)
                        .background(selected ? Color.accentColor : Color.clear, in: Circle())
                        .overlay { if selected { Circle().strokeBorder(.primary.opacity(0.4), lineWidth: 1.5) } }
                        .contentShape(Circle())
                }
                .buttonStyle(.plain).help(item.hint)
                .accessibilityLabel(item.rawValue)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .disabled(document.proposalModel.hasComparison)
        .padding(vertical ? 6 : 0)
        .background {
            if vertical {
                if opaque { Capsule().fill(Color(nsColor: .windowBackgroundColor)) }
                else { Capsule().fill(.regularMaterial) }
            }
        }
        .overlay { if vertical { Capsule().strokeBorder(Color(nsColor: .separatorColor), lineWidth: 0.5) } }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Drawing tools")
    }
}

/// Reserve the context strip at all board sizes. Docking the floating controls
/// here must not trigger another map transform or a placement feedback loop.
struct BoardContext: View {
    let board: BoardPresentation
    let document: MapDocument
    let inspection: CanvasInspection
    let anchors: RepresentationAnchorEditor
    @State private var precision = false
    @State private var anchorOptions = false
    @State private var labelOptions = false

    private var target: String? {
        if board.tool == .anchors, let subject = anchors.selectionName {
            return "\(anchors.layerName ?? "Feature") · \(subject)"
        }
        if board.tool == .labels, let label = document.state.selectedLabel {
            let layer = document.state.layers.first { $0.id == label.layerID }?.name ?? "Missing layer"
            return "\(layer) · Label #\(label.featureID)"
        }
        return nil
    }
    private var layer: String {
        if let target { return target }
        if board.tool == .labels { return "Choose a label" }
        if board.tool == .anchors { return anchors.message ?? (anchors.inspecting ? "Inspecting…" : "Choose a feature") }
        let state = document.state
        if state.selectedLayerIDs.count > 1 { return "\(state.selectedLayerIDs.count) layers" }
        return state.layers.first { $0.id == state.selectedLayerID }?.name ?? "All layers"
    }

    var body: some View {
        HStack(spacing: 10) {
            if board.placement == .docked {
                BoardTools(board: board, document: document, vertical: false)
                Divider().frame(height: 18)
            }
            if board.tool == .anchors {
                HStack(spacing: 6) {
                    Image(systemName: anchors.refusal == nil ? "point.topleft.down.to.point.bottomright.curvepath" : "lock.fill")
                        .accessibilityLabel(anchors.refusal ?? "Drawing only")
                    Text(layer).truncationMode(.middle).help(layer)
                    if anchors.inspection != nil && !anchors.waitingForFrame && !anchors.inspecting {
                        Text(anchors.scopeName).fontWeight(.medium).truncationMode(.middle).help(anchors.scopeName)
                        if let distance = anchors.deviation {
                            Text("Δ " + distance).monospacedDigit().fixedSize()
                                .accessibilityLabel("Deviation from source \(distance)")
                        }
                    }
                }
            } else {
                Label("Map", systemImage: "map")
                chevron
                Text(layer).fontWeight(.medium).truncationMode(.middle).help(layer)
            }
            if board.tool == .labels {
                Button { board.labels.editor?.findLabel() } label: {
                    Label("Find Label", systemImage: "text.magnifyingglass")
                }
                .fixedSize()
                .help("Find a visible label by name, layer or feature ID (F)")
            }
            if board.tool == .pan, let selected = inspection.selection {
                Text("\(selected.ids.count) selected").monospacedDigit().foregroundStyle(.secondary)
            }
            chevron
            if board.tool == .anchors {
                Button("Anchors") { anchorOptions.toggle() }
                    .accessibilityLabel("Anchor Options")
                    .fixedSize()
                    .help("Show source geometry, snapping and reset for this feature")
                    .popover(isPresented: $anchorOptions) {
                        ScrollView {
                            RepresentationAnchorBar(editor: anchors, selectScale: { target in
                                anchorOptions = false
                                board.viewScale(target)
                            })
                        }.lineLimit(nil).frame(width: 340, height: 320).padding(8)
                    }
            } else if board.tool == .labels, board.labels.docked {
                Button("Label Options") { labelOptions.toggle() }
                    .popover(isPresented: $labelOptions) {
                        LabelActions(panel: board.labels)
                    }
            } else {
                Text(board.tool.rawValue).fontWeight(.medium)
            }
            Spacer(minLength: 4)
            if board.tool == .pan, board.light == nil {
                Menu("Edit Geography", systemImage: "point.3.connected.trianglepath.dotted") {
                    if let layer = document.state.layers.first(where: { $0.id == document.state.selectedLayerID }),
                       layer.kind == "vector", document.state.selectedLayerIDs.count == 1 {
                        Button("Edit Geography in \(layer.name)…") { document.showGeographicFeatures(nil) }
                    } else {
                        Text("Select one vector layer in Workbench to edit its geography.")
                    }
                    Divider()
                    Button("Edit Drawing Anchors") { board.choose(.anchors) }
                    Button("Draw on Page") { board.drawOnPage() }.disabled(!board.layoutAvailable)
                    if !board.layoutAvailable { Text("Enable Layout in Settings to use page tools.") }
                }.disabled(document.proposalModel.hasComparison)
                .help("Edit a local copy, move drawing anchors, or choose the Layout pen")
            }
            if board.light != nil {
                Button("Close Relief") { board.showLight(nil) }
            } else {
                let terrain = document.state.layers.filter { $0.kind == "terrain" }
                if terrain.count == 1, let layer = terrain.first {
                    Button("Relief", systemImage: "sun.max") { board.showLight(layer.id) }
                        .help("Edit lighting for \(layer.name)")
                } else {
                    Menu("Relief", systemImage: "sun.max") {
                        if terrain.isEmpty { Text("Import elevation data to add a terrain layer.") }
                        ForEach(terrain, id: \.id) { layer in
                            Button(layer.name) { board.showLight(layer.id) }
                        }
                    }.fixedSize()
                }
            }
            Button { precision.toggle() } label: {
                Label("Precision", systemImage: "ruler")
            }.buttonStyle(.borderless)
                .help("Inspect exact map coordinates, scale and selected bounds")
                .popover(isPresented: $precision) { details }
            Divider().frame(height: 18)
            HStack(spacing: 4) {
                Image(systemName: "location.north.fill")
                Text("N").font(.caption.weight(.semibold))
            }.accessibilityElement(children: .ignore)
                .accessibilityLabel("Grid north is up").help("Grid north")
        }
        .font(.callout).lineLimit(1).padding(.horizontal, 14)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.bar).overlay(alignment: .bottom) { Divider() }
        .onChange(of: board.active) {
            if !board.active { precision = false; anchorOptions = false }
        }
        .onChange(of: board.tool) { anchorOptions = false; labelOptions = false }
        .onChange(of: board.labels.docked) { if !board.labels.docked { labelOptions = false } }
    }

    private var chevron: some View {
        Image(systemName: "chevron.right").font(.caption2.weight(.medium)).foregroundStyle(.tertiary)
            .accessibilityHidden(true)
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 10) {
            StudioHeading("Map precision", isTarget: true)
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let target { StudioSourceRow("Editing", target) }
                    if let frame = inspection.frame {
                        let center = frame.coordinate(CGPoint(x: frame.size.width/2, y: frame.size.height/2))
                        StudioSourceRow("CRS", document.state.crs)
                        StudioSourceRow("Horizontal unit", inspection.horizontalUnit ?? "Unavailable")
                        let scale = document.state.scaleDenominator
                        StudioSourceRow("Scale", scale.isFinite && scale > 0 ? "1∶" + String(scale) : "Unavailable")
                        StudioSourceRow("Center X", String(Double(center.x)))
                        StudioSourceRow("Center Y", String(Double(center.y)))
                        StudioSourceRow("Map units per point", String(frame.step))
                        if let box = inspection.box, let selected = inspection.selection {
                            Divider()
                            StudioHeading("Table selection bounds")
                            let name = document.state.layers.first { $0.id == selected.layer }?.name ?? "Unavailable layer"
                            StudioSourceRow(name, "\(selected.ids.count) selected")
                            StudioSourceRow("X", "\(box.minX) … \(box.maxX)")
                            StudioSourceRow("Y", "\(box.minY) … \(box.maxY)")
                            Button("Zoom to Table Selection") { precision = false; board.locate() }
                                .disabled(!inspection.canZoom || document.proposalModel.hasComparison)
                        }
                    } else { Text("Waiting for the current map frame…") }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: 228)
            Button("Return to Canvas") { precision = false; board.focus() }
        }.textSelection(.enabled).monospacedDigit().lineLimit(nil)
            .padding(16).frame(width: 330)
    }
}
