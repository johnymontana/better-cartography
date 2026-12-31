// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// All distances are from the session's ground measurement. Positions
/// along a route are independent of dash phase and projected length.
extension SceneRouteReview {
    var actions: [String] {
        var text: [String] = []
        if hiddenM > 0 { text.append("Raise the camera or reverse the bearing to see behind the ridge.") }
        if unknownM > 0 { text.append("Check elevation gaps and uncertain edges. Leave unresolved stretches open.") }
        if clippedM > 0 { text.append("Widen the view or adjust the crop to include clipped sections.") }
        return text
    }

    func nextGap(after index: Int) -> Range<Double>? {
        guard runs.indices.contains(index) else { return nil }
        let start = runs[index].endM
        let end = index + 1 < runs.count ? runs[index + 1].startM : totalM
        guard end > start else { return nil }
        return start..<end
    }

    /// An interval between runs can contain several causes. Keep its
    /// offsets separate from the classified totals returned by the engine.
    var longestGap: Range<Double>? {
        let first = runs.first?.startM ?? totalM
        var widest: Range<Double>? = first > 0 ? 0..<first : nil
        for index in runs.indices {
            if let gap = nextGap(after: index),
               gap.upperBound - gap.lowerBound > (widest.map { $0.upperBound - $0.lowerBound } ?? 0) {
                widest = gap
            }
        }
        return widest
    }
}

@MainActor
struct TerrainRouteReview: View {
    let model: LayoutWorkspaceModel
    @Bindable var review: TerrainFrameReview
    let report: SceneRouteReport
    let compact: Bool
    @State private var focused: Int?

    private var selection: SceneRouteReview? { report.routes.first { $0.featureId == review.choice } }
    private func name(_ id: String) -> String {
        guard let item = review.features.first(where: { $0.featureId == id }) else { return "Missing route" }
        let layer = review.catalog.candidates.first { $0.layerId == item.layerId }?.name ?? "Missing layer"
        return "\(layer)  /  \(item.key)"
    }

    var body: some View {
        if let route = selection {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    if report.routes.count == 1 {
                        Text(name(route.featureId)).font(.headline).lineLimit(1).help(name(route.featureId))
                    } else {
                        Picker("Route", selection: $review.choice) {
                            ForEach(report.routes, id: \.featureId) { item in
                                Text(name(item.featureId) + (item.requiredGap ? " · Gap" : " · Visible")).tag(item.featureId)
                            }
                        }.onChange(of: review.choice) { _, _ in focused = nil }
                    }
                    Spacer()
                    Text("\(Self.distance(route.totalM)) total").fontWeight(.medium).monospacedDigit()
                }
                ScrollView {
                    if compact {
                        VStack(alignment: .leading, spacing: 12) {
                            routePreview(route)
                            measurements(route)
                        }
                    } else {
                        HStack(alignment: .top, spacing: 20) {
                            routePreview(route)
                            Divider()
                            measurements(route).frame(width: 304)
                        }
                    }
                }
            }
        }
    }

    private func routePreview(_ route: SceneRouteReview) -> some View {
        let run = focused.flatMap { route.runs.indices.contains($0) ? route.runs[$0] : nil }
        return VStack(alignment: .leading, spacing: 10) {
            GeometryReader { geometry in
                if model.pageTerrain.ready == model.terrainKey, model.pageTerrain.warnings.isEmpty,
                   let request = previewRequest(geometry.size, focusedOn: run) {
                    ZStack {
                        StudioPagePreview(engine: model.document.engine, request: request)
                    }
                    .accessibilityLabel(run == nil ? "Full terrain frame" : "Detail at the middle of this visible run")
                } else if model.pageTerrain.preparing {
                    ProgressView("Preparing page…").frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    Text(model.pageTerrain.warnings.first ?? "The page preview is unavailable.").padding()
                }
            }
            .frame(height: compact ? 190 : 302)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
            .clipShape(RoundedRectangle(cornerRadius: 8))
            HStack {
                Button("Whole Frame") { focused = nil }.disabled(run == nil)
                Spacer()
                if let index = focused, run != nil {
                    Button("Previous", systemImage: "chevron.left") { focused = index - 1 }
                        .labelStyle(.iconOnly).disabled(index == 0)
                    Text("Run \(index + 1) of \(route.runCount)").monospacedDigit()
                    Button("Next", systemImage: "chevron.right") { focused = index + 1 }
                        .labelStyle(.iconOnly).disabled(index + 1 >= route.runs.count)
                } else {
                    Text("\(route.runCount) visible runs").foregroundStyle(.secondary)
                    Button("Inspect Runs") { focused = 0 }.disabled(route.runs.isEmpty)
                }
            }
            if let run, let index = focused {
                Text("\(Self.distance(run.startM)) – \(Self.distance(run.endM)) from the start · Stroke offset \(run.phasePt.formatted(.number.precision(.fractionLength(0...2)))) pt")
                    .monospacedDigit()
                    .help("The projected stroke offset preserves dash phase along this part of the route.")
                if let gap = route.nextGap(after: index) {
                    Text("Unshown after this run · \(Self.distance(gap.lowerBound)) – \(Self.distance(gap.upperBound))")
                        .fontWeight(.medium)
                }
            } else {
                if route.requiredGap, let gap = route.longestGap {
                    Text("Longest gap · \(Self.distance(gap.lowerBound)) – \(Self.distance(gap.upperBound)) from the start")
                        .fontWeight(.medium).monospacedDigit()
                }
                Text("The line and its casing stop together. Inspect a visible run to find its position along the original route.")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Reuse the actual page renderer with a separate read-only pasteboard.
    /// Focus never changes the page's zoom, frame camera or route geometry.
    private func previewRequest(_ size: CGSize, focusedOn run: SceneRouteRun?) -> LayoutPageDrawRequest? {
        guard let page = model.selectedPage, let item = model.selectedTerrainItem,
              let epoch = model.session(), item.id == report.artId,
              let frame = LayoutFrameContents(terrain: review.frame, item: item, items: model.pageItems, epoch: epoch)
        else { return nil }
        let board = Self.pasteboard(frame: frame, page: CGSize(width: page.width, height: page.height),
                                    viewport: size, run: run)
        return LayoutPageDrawRequest(page: page, pasteboard: board, generation: model.document.state.pageGeneration,
                                     mapGeneration: model.document.state.refreshGeneration,
                                     terrainGeneration: model.pageTerrain.generation)
    }

    static func pasteboard(frame: LayoutFrameContents, page: CGSize, viewport: CGSize,
                           run: SceneRouteRun?) -> LayoutPasteboard {
        let rotation = CGAffineTransform(rotationAngle: frame.boxAngle)
        let box = frame.box
        let bounds = box.applying(rotation)
        let scale = min(viewport.width / bounds.width, viewport.height / bounds.height)
        let zoom = min(LayoutPasteboard.zoomRange.upperBound, max(0.001, scale * (run == nil ? 0.99 : 4)))
        let offset = run.map {
            CGPoint(x: $0.midXPt - box.width / 2, y: $0.midYPt - box.height / 2).applying(rotation)
        } ?? .zero
        return LayoutPasteboard(zoom: zoom, pan: CGSize(width: (page.width / 2 - box.midX - offset.x) * zoom,
                                                        height: (page.height / 2 - box.midY - offset.y) * zoom))
    }

    private func measurements(_ route: SceneRouteReview) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Ground length").font(.headline)
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 10) {
                lengths("Visible", "eye", route.visibleM, route.totalM)
                lengths("Hidden", "eye.slash", route.hiddenM, route.totalM)
                lengths("Unknown", "questionmark.diamond", route.unknownM, route.totalM)
                lengths("Clipped", "arrow.up.right.square", route.clippedM, route.totalM)
            }.monospacedDigit()
            Text("\(report.measurementMethod) · \(report.spacingM.formatted()) m terrain spacing")
                .font(.callout).foregroundStyle(.secondary)
            Divider()
            if route.requiredGap {
                Label("Required route has a gap", systemImage: "exclamationmark.triangle").font(.headline)
                ForEach(route.actions, id: \.self) { action in Text(action) }
                Text("Use a labeled inset if continuity matters. A bridge or tunnel needs its own elevation data.")
                    .foregroundStyle(.secondary)
            } else {
                Label("The whole route is visible", systemImage: "checkmark.circle").font(.headline)
            }
        }.fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
    }

    private func lengths(_ name: String, _ icon: String, _ value: Double, _ total: Double) -> some View {
        GridRow {
            Label(name, systemImage: icon)
            Text(Self.distance(value)).gridCellAnchor(.trailing)
            Text(Self.share(value, of: total)).gridCellAnchor(.trailing).foregroundStyle(.secondary)
        }.accessibilityElement(children: .combine)
    }

    static func distance(_ metres: Double) -> String {
        if metres > 0 && metres < 0.1 { return "<0.1 m" }
        return metres.formatted(.number.precision(.fractionLength(0...1))) + " m"
    }

    static func share(_ part: Double, of total: Double) -> String {
        guard total > 0 else { return "—" }
        if part > 0 && part < total * 0.0001 { return "<0.01%" }
        if part < total && part > total * 0.9999 { return ">99.99%" }
        return (part / total).formatted(.percent.precision(.fractionLength(0...2)))
    }
}
