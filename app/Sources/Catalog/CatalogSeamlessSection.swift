// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

@MainActor
struct CatalogSeamlessSection: View {
    @Bindable var model: CatalogSearchModel
    let descriptor: CatalogDatasetDescriptor

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 9) {
                HStack {
                    Button { model.showSourceFootprints() } label: {
                        Label("Show source footprints", systemImage: "square.3.layers.3d")
                    }
                    .disabled(model.findingSurveys)
                    if model.findingSurveys {
                        ProgressView().controlSize(.small)
                        Button("Cancel") { model.cancelSurveySearch() }
                    }
                }
                Text(descriptor.network.sends).font(.caption).foregroundStyle(.secondary)
                if let error = model.surveyError {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
                if let search = model.surveySearch, search.datasetId == descriptor.id {
                    if search.stored, let selection = search.selection {
                        CatalogFootprintInspector(assets: selection.assets)
                            .id(selection.release.id)
                    } else {
                        ForEach(search.conflicts) { conflict in
                            Text(conflict.reason).foregroundStyle(.secondary)
                        }
                    }
                }
                ViewThatFits {
                    HStack { alternatives }
                    VStack(alignment: .leading) { alternatives }
                }
                .controlSize(.small)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(6)
        } label: {
            Label("USGS Seamless 1 m · Limited coverage", systemImage: "mountain.2")
        }
        .onDisappear { model.cancelSurveySearch() }
    }

    @ViewBuilder private var alternatives: some View {
        Button("Compare project survey") { model.select(CatalogSurveyChoice.dataset) }
        Button("View 1/3 arc-second coverage") { model.select("usgs.3dep-13as") }
    }
}

private extension CatalogSeamlessTile.Kind {
    var color: Color {
        switch self {
        case .survey: .teal
        case .blend: .purple
        case .backfillBlend: .pink
        case .interpolated: .blue
        case .backfill: .orange
        case .unknown: .gray
        }
    }
}

/// North-up grid for the review pane and the reopened layer. Only a tap
/// or the labelled keyboard controls change the selected metre cell.
@MainActor
struct CatalogFootprintInspector: View {
    private typealias Tile = CatalogSeamlessTile
    private typealias Cell = Tile.Cell
    private let tiles: [Tile]
    @State private var selected: Cell?

    init(assets: [CatalogResolvedAsset]) {
        let source = assets.compactMap { $0.item?.seamless }
        tiles = source.count <= 4 && source.allSatisfy(\.valid) ? source : []
    }

    var body: some View {
        if let grid = Bounds(tiles) {
            let cell = selected ?? grid.midpoint
            VStack(alignment: .leading, spacing: 7) {
                Text("Inspect a cell").font(.headline)
                Text("1 m grid spacing alone cannot establish accuracy. Check the source evidence for each cell.")
                    .foregroundStyle(.secondary)
                map(grid, cell: cell)
                legend
                if let tile = tiles.first(where: { cell.isInside($0.window) }) {
                    readout(tile, at: cell)
                } else {
                    Text("Outside the reviewed tiles.")
                }
                Text("NAD83(2011) Conus Albers · EPSG:6350 · NAVD88 (GEOID18), metres")
                    .foregroundStyle(.secondary)
            }
            .font(.caption)
        } else {
            Label("Source quality unknown. No usable footprint window.", systemImage: "questionmark.circle")
        }
    }

    private var legend: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 116), alignment: .leading)], alignment: .leading, spacing: 5) {
            ForEach(Tile.Kind.allCases, id: \.self) { kind in
                if let example = tiles.lazy.compactMap({ $0.example(of: kind) }).first {
                    Button { selected = example } label: {
                        HStack(spacing: 4) {
                            Circle().fill(kind.color).frame(width: 9, height: 9)
                            Text(kind.label)
                        }
                    }
                    .buttonStyle(.plain)
                    .help("Inspect an example cell · \(kind.label)")
                }
            }
        }
    }

    private func readout(_ tile: Tile, at cell: Cell) -> some View {
        let evidence = tile.footprint(at: cell)
        let kind = evidence?.kind ?? .unknown
        return VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 5) {
                Circle().fill(kind.color).frame(width: 10, height: 10)
                Text(kind.label).bold()
                Text(verbatim: cell.centre).monospacedDigit()
            }
            if let source = evidence?.workunit {
                Text(verbatim: [source, evidence?.secondary].compactMap { $0 }.joined(separator: " + "))
            }
            if let resolution = evidence?.resolutionM {
                Text("Source resolution \(resolution.formatted(.number.precision(.fractionLength(0...7)))) m")
            }
            if let first = evidence?.collectedFrom, let last = evidence?.collectedThrough {
                Text("Collected \(first) – \(last)")
            }
            Text("\(tile.name) · generation \(tile.tileVersion) · \(tile.productionDate) · spec \(tile.spec)")
            Text("Whole tile · \(tile.listedBytes) bytes listed · \(tile.verifiedBytes) verified")
                .foregroundStyle(.secondary)
        }
        .textSelection(.enabled)
    }

    private func map(_ grid: Bounds, cell: Cell) -> some View {
        GeometryReader { geometry in
            let fit = grid.fit(geometry.size)
            Canvas { context, _ in
                for tile in tiles {
                    context.fill(Path(fit.rect(tile.window)), with: .color(.gray))
                    for footprint in tile.footprints {
                        var mask = Path()
                        for edges in footprint.rectangles { mask.addRect(fit.rect(edges)) }
                        context.fill(mask, with: .color(footprint.kind.color), style: FillStyle(antialiased: false))
                    }
                    context.stroke(Path(fit.rect(tile.window)), with: .color(.primary.opacity(0.6)), lineWidth: 1)
                }
                let point = fit.rect([cell.x, cell.y, cell.x + 1, cell.y + 1])
                let radius = max(4, point.width / 2)
                let marker = Path(ellipseIn: CGRect(x: point.midX - radius, y: point.midY - radius,
                                                    width: radius * 2, height: radius * 2))
                context.stroke(marker, with: .color(.black), lineWidth: 4)
                context.stroke(marker, with: .color(.white), lineWidth: 2)
            }
            .background(.quaternary, in: .rect(cornerRadius: 6))
            .contentShape(Rectangle())
            .onTapGesture(coordinateSpace: .local) { point in
                if let hit = fit.hit(point) { selected = hit }
            }
            .focusable()
            .onMoveCommand { direction in
                let next: Cell
                switch direction {
                case .left: next = Cell(x: cell.x - 1, y: cell.y)
                case .right: next = Cell(x: cell.x + 1, y: cell.y)
                case .up: next = Cell(x: cell.x, y: cell.y + 1)
                case .down: next = Cell(x: cell.x, y: cell.y - 1)
                default: return
                }
                if tiles.contains(where: { next.isInside($0.window) }) { selected = next }
            }
            .help("Click a cell or use the arrow keys to inspect adjacent cells.")
            .accessibilityLabel("Source footprints · North up")
            .accessibilityHint("Choose a source class below to inspect an example cell.")
        }
        .frame(height: 150)
    }

    private struct Bounds {
        let west, south, east, north: Int

        init?(_ tiles: [Tile]) {
            guard let w = tiles.map({ $0.window[0] }).min(), let s = tiles.map({ $0.window[1] }).min(),
                  let e = tiles.map({ $0.window[2] }).max(), let n = tiles.map({ $0.window[3] }).max() else { return nil }
            west = w
            south = s
            east = e
            north = n
        }

        var midpoint: Cell { Cell(x: west + (east - west) / 2, y: south + (north - south) / 2) }

        func fit(_ size: CGSize) -> Fit {
            let width = CGFloat(east - west), height = CGFloat(north - south)
            let scale = min(size.width / width, size.height / height)
            return Fit(grid: self, scale: scale, left: (size.width - scale * width) / 2,
                       top: (size.height - scale * height) / 2)
        }
    }

    private struct Fit {
        let grid: Bounds
        let scale, left, top: CGFloat

        func rect(_ edges: [Int]) -> CGRect {
            CGRect(x: left + CGFloat(edges[0] - grid.west) * scale, y: top + CGFloat(grid.north - edges[3]) * scale,
                   width: CGFloat(edges[2] - edges[0]) * scale, height: CGFloat(edges[3] - edges[1]) * scale)
        }

        func hit(_ point: CGPoint) -> Cell? {
            guard scale > 0 else { return nil }
            let x = grid.west + Int(floor((point.x - left) / scale))
            let y = grid.north - 1 - Int(floor((point.y - top) / scale))
            guard grid.west <= x, x < grid.east, grid.south <= y, y < grid.north else { return nil }
            return Cell(x: x, y: y)
        }
    }
}
