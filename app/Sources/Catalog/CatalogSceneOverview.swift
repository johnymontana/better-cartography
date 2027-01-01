// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Metadata-only extent overview. The search can return hundreds of
/// scenes. Group identical footprints and months before drawing.
struct CatalogSceneOverview: View {
    let search: CatalogSceneSearch
    let area: CatalogGeographicBounds?

    private var dates: [(String, Int)] {
        let months = search.candidates.compactMap { $0.datetime.map { String($0.prefix(7)) } }
        return Dictionary(grouping: months, by: { $0 }).map { ($0.key, $0.value.count) }.sorted { $0.0 < $1.0 }
    }

    var body: some View {
        let histogram = dates
        let footprints = Set(search.candidates.compactMap(\.bbox))
        VStack(alignment: .leading, spacing: 6) {
            if let area, !footprints.isEmpty {
                Text("Scene bounds and search area").font(.caption.weight(.medium))
                Canvas { context, size in
                    let west = min(area.west, footprints.map(\.west).min() ?? area.west)
                    let east = max(area.east, footprints.map(\.east).max() ?? area.east)
                    let south = min(area.south, footprints.map(\.south).min() ?? area.south)
                    let north = max(area.north, footprints.map(\.north).max() ?? area.north)
                    guard east > west, north > south else { return }
                    func box(_ bounds: CatalogGeographicBounds) -> Path {
                        let dx = (size.width - 8) / CGFloat(east - west)
                        let dy = (size.height - 8) / CGFloat(north - south)
                        return Path(CGRect(x: 4 + CGFloat(bounds.west - west) * dx,
                                           y: 4 + CGFloat(north - bounds.north) * dy,
                                           width: max(2, CGFloat(bounds.east - bounds.west) * dx),
                                           height: max(2, CGFloat(bounds.north - bounds.south) * dy)))
                    }
                    for bounds in footprints {
                        context.fill(box(bounds), with: .color(.blue.opacity(0.07)))
                        context.stroke(box(bounds), with: .color(.blue.opacity(0.5)), lineWidth: 1)
                    }
                    context.stroke(box(area), with: .color(.orange), lineWidth: 3)
                }
                .frame(height: 90)
                .accessibilityLabel("\(footprints.count) distinct scene bounds in blue. Search area in orange.")
                Text("Blue · scene bounds    Orange · search area").font(.caption2).foregroundStyle(.secondary)
            }
            if let first = histogram.first, let last = histogram.last {
                Text("Scenes by month · \(first.0) to \(last.0)").font(.caption)
                let peak = max(1, histogram.map { $0.1 }.max() ?? 1)
                ScrollView(.horizontal, showsIndicators: true) {
                    HStack(alignment: .bottom, spacing: 3) {
                        ForEach(histogram.indices, id: \.self) { i in
                            let month = histogram[i]
                            RoundedRectangle(cornerRadius: 1)
                                .fill(.tint)
                                .frame(width: 8, height: 40 * CGFloat(month.1) / CGFloat(peak))
                                .help("\(month.0) · \(month.1) scenes")
                                .accessibilityLabel("\(month.0), \(month.1) scenes")
                        }
                    }.frame(height: 44, alignment: .bottom)
                }
            }
            Text("Compare local clear coverage before choosing scenes. The estimate counts vegetation, bare ground and water within the area. Snow, shadows and uncertain pixels are excluded.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct CatalogSceneActions: View {
    let candidate: CatalogSceneCandidate
    let preview: CatalogSceneReadResult?
    let request: (CatalogScenePurpose) -> Void
    let use: () -> Void

    var body: some View {
        let mask = candidate.assets.contains { $0.key == "scl" && $0.role == "info" }
        VStack(alignment: .leading, spacing: 6) {
            if let evidence = candidate.coverage, let percent = evidence.clearPercent {
                Text("\(percent, specifier: "%.1f")% locally clear · \(evidence.observed) of \(evidence.inside) cells observed")
                    .font(.caption.weight(.medium))
            } else {
                Text(mask ? "Local coverage unknown" : "Local coverage unknown · no mask")
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                Button("Check Mask") { request(.mask) }.disabled(!mask)
                Button("Preview Bands") { request(.preview) }
            }
            .controlSize(.small)
            if let png = preview?.previewPng, let bytes = Data(base64Encoded: png), let image = NSImage(data: bytes) {
                Image(nsImage: image).resizable().interpolation(.none).scaledToFit()
                    .frame(maxHeight: 155)
                    .accessibilityLabel("Styled red, green and blue preview of \(candidate.itemId)")
                Text("10 m RGB · full rectangular export grid · display range 0–0.3").font(.caption)
                if let ranges = preview?.bandRanges, ranges.count == 3 {
                    Text("Reflectance before styling").font(.caption.weight(.medium))
                    ForEach(ranges.indices, id: \.self) { i in
                        if ranges[i].count == 2 {
                            Text("\(["Red", "Green", "Blue"][i])  \(ranges[i][0], specifier: "%.4f") to \(ranges[i][1], specifier: "%.4f")")
                                .font(.caption.monospacedDigit())
                        }
                    }
                }
                Button("Use Only This Scene and Stretch", action: use)
            }
            Divider()
        }
    }
}
