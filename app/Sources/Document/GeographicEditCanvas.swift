// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Fitted source-layer paths and preview overlays share the exact same
/// logical-point coordinates. Rust owns fitting, hit testing and snapping.
struct GeographicSurface: Decodable, Sendable {
    struct Route: Decodable, Sendable {
        let id: String
        let points: [[Double]]
    }
    let widthPt, heightPt: Double
    let paths: [Route]
}

struct GeographicAdjustment: Decodable, Sendable {
    struct Hit: Decodable, Sendable {
        let id: String
        let segment: Bool
    }
    let requested, position: [Double]
    let snapped: Hit?
    let affected: [String]
    let overlay: [GeographicSurface.Route]
}

struct GeographicMoveControls: View {
    @Bindable var model: GeographicEditModel
    let info: GeographicInspection

    private func featurePicker(_ title: String, selection: Binding<String>, empty: String) -> some View {
        Picker(title, selection: selection) {
            Text(empty).tag("")
            ForEach(info.features.filter { $0.id != model.draft.id }) { feature in
                Text("\(feature.sources.joined(separator: ", ")) • \(feature.id)").tag(feature.id)
            }
        }
    }

    var body: some View {
        Picker("Move", selection: $model.draft.mode) {
            Text("Vertex").tag("vertex")
            if info.family != "point" { Text("Segment").tag("segment") }
            Text("Whole feature").tag("feature")
        }.pickerStyle(.segmented)
        if info.family == "polygon" && model.draft.mode == "vertex" {
            featurePicker("Shared boundary", selection: $model.draft.neighbor, empty: "Independent edit")
        }
        Picker("Snap to", selection: $model.draft.snap) {
            Text("Off").tag("off")
            Text("Vertices").tag("vertex")
            Text("Segments").tag("segment")
            Text("Both").tag("both")
        }.pickerStyle(.segmented)
        if model.draft.snap != "off" {
            featurePicker("Snap targets", selection: $model.draft.target, empty: "All other eligible features")
            TextField("Tolerance", text: $model.draft.tolerance)
            Picker("Tolerance unit", selection: $model.draft.snapUnit) {
                Text("Canvas points (0–80)").tag("screen_points")
                if info.metresPerUnit != nil { Text("Projected ground metres").tag("ground_metres") }
            }
        }
    }
}

struct GeographicEditCanvas: View {
    @Bindable var model: GeographicEditModel
    let surface: GeographicSurface
    @GestureState private var gesture: DragGesture.Value?

    var body: some View {
        let selection = model.draft.id
        let neighbor = model.draft.neighbor
        let paths = surface.paths
        let overlay = model.adjustment?.overlay ?? []
        let guide = gesture
        Text("Drag a handle on the selected feature, or enter its indices and destination above. A segment starts at the chosen vertex. A whole feature moves by the selected handle.")
            .font(.callout)
        Canvas { context, _ in
            for route in paths {
                let selected = route.id == selection
                let peer = route.id == neighbor
                Self.draw(route, in: &context, color: selected ? .accentColor : (peer ? .purple : .secondary),
                          weight: selected || peer ? 2 : 1, dashed: false)
            }
            for route in overlay {
                Self.draw(route, in: &context, color: .orange, weight: 3, dashed: true)
            }
            if let guide {
                var line = Path()
                line.move(to: guide.startLocation)
                line.addLine(to: guide.location)
                context.stroke(line, with: .color(.primary), style: StrokeStyle(lineWidth: 2, dash: [2, 3]))
            }
        }
        .frame(width: surface.widthPt, height: surface.heightPt)
        .background(.quaternary)
        .clipped()
        .contentShape(Rectangle())
        .gesture(DragGesture(minimumDistance: 2, coordinateSpace: .local)
            .updating($gesture) { value, state, _ in state = value }
            .onEnded { value in
                model.draft.drag = .init(start: value.startLocation, end: value.location)
                model.preview()
            })
        .accessibilityLabel("Geographic canvas. Use the feature, move and coordinate controls for keyboard editing.")
        .accessibilityValue("\(paths.count) paths. Selected feature \(selection).")
        Text("Selected • solid heavy line    Preview • dashed orange line").font(.caption)
    }

    private static func draw(_ route: GeographicSurface.Route, in context: inout GraphicsContext,
                             color: Color, weight: CGFloat, dashed: Bool) {
        var path = Path()
        var nodes = Path()
        let radius = weight + 1
        for (index, pair) in route.points.enumerated() where pair.count == 2 {
            let point = CGPoint(x: pair[0], y: pair[1])
            if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
            nodes.addEllipse(in: CGRect(x: point.x - radius, y: point.y - radius, width: 2 * radius, height: 2 * radius))
        }
        context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: weight, dash: dashed ? [6, 3] : []))
        context.fill(nodes, with: .color(color))
    }
}

struct GeographicMoveSummary: View {
    let result: GeographicAdjustment

    private func xy(_ pair: [Double]) -> String {
        pair.map { String($0) }.joined(separator: ", ")
    }

    var body: some View {
        VStack(alignment: .leading) {
            Text("Requested XY (\(xy(result.requested))) • Final XY (\(xy(result.position)))")
            if let hit = result.snapped {
                Text("Snapped to \(hit.segment ? "segment" : "vertex") on \(hit.id)")
            } else {
                Text("No snap applied")
            }
            Text("Affected features • \(result.affected.joined(separator: ", "))")
        }.textSelection(.enabled)
    }
}
