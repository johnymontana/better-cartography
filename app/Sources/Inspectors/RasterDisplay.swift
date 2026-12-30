// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Describe the renderer's committed scale decision. The sampled bounding
/// rectangle says where pixels could fall, never that pixels were drawn.
enum RasterDisplay {
    enum Cause: Equatable {
        case hidden(String), transparent(String), scale(String)

        var guidance: String {
            switch self {
            case .hidden(let name): "Hidden · Show \(name) in Layers."
            case .transparent(let name): "Transparent · Increase opacity on \(name)."
            case .scale(let name): "Outside scale range · Zoom or change Hide beyond on \(name)."
            }
        }
    }

    @MainActor static func cause(id: String, state: DocumentState) -> Cause? {
        var current: String? = id
        var visited: Set<String> = []
        while let next = current, visited.insert(next).inserted, let layer = state.layers.first(where: { $0.id == next }) {
            if !layer.visible { return .hidden(layer.name) }
            if layer.opacity == 0 { return .transparent(layer.name) }
            current = layer.parentId
        }
        if let owner = state.hiddenByScale[id], let layer = state.layers.first(where: { $0.id == owner }) {
            return .scale(layer.name)
        }
        return nil
    }

    // GDAL can embed the original signed URL and redirects in one error,
    // including percent-encoded /vsicurl paths. Keep such diagnostics local.
    static func diagnostic(_ message: String) -> String {
        let lower = message.lowercased()
        if lower.contains("://") || lower.contains("/vsicurl") || lower.contains("%3a%2f%2f") {
            return "Couldn’t read the remote raster. Check the connection and source access, then choose Recheck."
        }
        return message
    }

    static func intersects(_ a: ViewExtent, _ b: ViewExtent) -> Bool {
        a.minX < b.maxX && a.maxX > b.minX && a.minY < b.maxY && a.maxY > b.minY
    }

    static func problem(_ bands: BandStyleSpec, count: UInt32) -> String? {
        let used: [UInt32]
        switch bands {
        case let .singleBand(band, _, lo, hi, _):
            if let lo, let hi, lo >= hi { return "Min must be less than Max. Edit the stretch or choose From data." }
            used = [band]
        case let .rgb(red, green, blue, alpha, _):
            used = [red, green, blue] + [alpha].compactMap { $0 }
        }
        if let missing = used.first(where: { !RasterOptions.available($0, count: count) }) {
            return "Band \(missing) is unavailable. Select a band in this file."
        }
        return nil
    }
}

extension MapDocument {
    func recheckRaster(_ id: String) throws {
        try engine.retryRasterRender(layerId: id)
        state.refresh(from: engine)
    }
}

struct RasterReadout: View {
    let state: DocumentState
    let layerID: String
    let source: RasterLayerInspection?
    let failure: String?
    let retry: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                if state.scaleDenominator.isFinite && state.scaleDenominator > 0 {
                    Text("Scale 1∶\(state.scaleDenominator.formatted(.number.precision(.significantDigits(1...6))))")
                        .monospacedDigit()
                } else {
                    Text("Scale unavailable")
                }
                Spacer()
                Button("Recheck", action: retry).controlSize(.small)
                    .help("Read this raster’s metadata again without changing its style")
            }
            if let cause = RasterDisplay.cause(id: layerID, state: state) {
                Label(cause.guidance, systemImage: "eye.slash")
            }
            if let failure {
                Label("Source unavailable", systemImage: "exclamationmark.triangle")
                    .fontWeight(.medium)
                Text("Restore the source or its connection, then choose Recheck.")
                TerrainDiagnosticsView(messages: [failure])
            } else if let source, source.displayCrs == state.crs {
                metadata(source)
            } else {
                Text("Reading source metadata…").foregroundStyle(.secondary)
            }
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private func metadata(_ report: RasterLayerInspection) -> some View {
        let info = report.info
        Text("\(info.driver) · \(info.width) × \(info.height) px · \(info.bands) \(info.bands == 1 ? "band" : "bands")")
            .foregroundStyle(.secondary)
        if let bounds = report.sampledExtent {
            let size = state.canvasSize
            let view = fitViewExtent(extent: state.extent, width: size.width, height: size.height)
            let overlaps = RasterDisplay.intersects(bounds, view)
            DisclosureGroup(overlaps ? "Source bounds overlap view" : "Source bounds outside view") {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Sampled bounds · \(report.displayCrs)")
                    Text("X  \(bounds.minX.formatted()) … \(bounds.maxX.formatted())")
                    Text("Y  \(bounds.minY.formatted()) … \(bounds.maxY.formatted())")
                    Text("Bounds include transparent and NoData cells.")
                    Text(info.crsWkt ?? "Source CRS unspecified").textSelection(.enabled)
                }
                .font(.caption).monospacedDigit().frame(maxWidth: .infinity, alignment: .leading)
            }
            if !overlaps { Text("Use Zoom to Fit (⌘0) to include the source.") }
        } else {
            Text("No projected bounds. Check the source georeferencing and display CRS.")
        }
    }
}
