// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

enum StudioGridText {
    static func dimensions(_ size: [UInt32]) -> String {
        guard size.count == 2 else { return "Unknown grid" }
        return "\(size[0]) × \(size[1])"
    }

    static func alignment(_ source: RasterGridInput) -> String {
        let a = source.affine
        guard a.count == 6 else { return "Pixel alignment unavailable" }
        if a[2] != 0 || a[4] != 0 {
            return "Affine transform · " + a.map { String($0) }.joined(separator: ", ")
        }
        return "Outer edge (\(a[0]), \(a[3])) · Pixel step (\(a[1]), \(a[5]))"
    }

    static func value(_ row: RasterSampleReport.Row, unit: String) -> String {
        guard row.valid, let value = row.value else {
            switch row.reason {
            case "nodata": return "NoData"
            case "outside_coverage": return "Outside coverage"
            default: return (row.reason ?? "missing").replacingOccurrences(of: "_", with: " ").capitalized
            }
        }
        return unit.isEmpty ? String(value) : "\(value) \(unit)"
    }

    static func unit(_ recipe: RasterSampleReport.Recipe) -> String {
        guard let band = recipe.input.bands.first(where: { $0.band == recipe.options.band }) else { return "" }
        if recipe.options.scaling == "preserve", band.scale != 1 || band.offset != 0 { return "raw" }
        return band.unit
    }
}

struct StudioGridFacts: View {
    let source: RasterGridInput
    var selectedBand: UInt32? = nil
    var body: some View {
        StudioSourceRow("Source grid", "\(StudioGridText.dimensions(source.size)) · EPSG:\(String(source.epsg))")
        Text(StudioGridText.alignment(source)).font(.caption).monospacedDigit()
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        if let selectedBand, let band = source.bands.first(where: { $0.band == selectedBand }) {
            StudioSourceRow("Band \(selectedBand)", "\(band.datatype) · \(band.unit.isEmpty ? "Unit unspecified" : band.unit)")
            StudioSourceRow("NoData", "\(band.nodata ?? "Unset") · \(band.masked ? "Masked" : "No mask")")
            StudioSourceRow("Scale / offset", "\(band.scale) / \(band.offset)")
        }
    }
}

/// Reading lineage is explicit. Only local engine metadata is consulted.
/// Never infer a recipe from a layer name or silently re-run a transfer.
struct StudioLayerRecipe: View {
    let document: MapDocument
    let layer: LayerSummary
    @State private var open = false
    @State private var preparing = false
    @State private var vector: DerivedVectorStatus?
    @State private var raster: RasterGridStatus?
    @State private var saved: RasterGridStatus?
    @State private var checking = false
    @State private var message: String?
    @State private var generation = 0

    private var controller: MapWindowController? { document.windowForSheet?.windowController as? MapWindowController }
    private var key: String { "\(layer.id)/\(document.state.refreshGeneration)/\(generation)/\(open)" }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if layer.kind == "raster" {
                Button("Prepare Raster…") { saved = nil; preparing = true }
                    .help("Crop, apply a polygon mask or reproject a local GeoTIFF")
            }
            DisclosureGroup("Recipe and source revisions", isExpanded: $open) {
                VStack(alignment: .leading, spacing: 6) {
                    if checking { ProgressView("Reading local sources…").controlSize(.small) }
                    if let message { Text(message).textSelection(.enabled) }
                    if let raster {
                        status(raster.stale, warnings: raster.warnings)
                        let request = raster.recipe.request
                        StudioSourceRow("Source", name(request.source))
                        StudioSourceRow("Target", "\(StudioGridText.dimensions(request.size)) · EPSG:\(String(request.targetEpsg))")
                        StudioSourceRow("Valid pixels", raster.recipe.validPixels.formatted())
                        StudioSourceRow("Source SHA-256", raster.recipe.sourceSha256)
                        StudioSourceRow("Result SHA-256", raster.recipe.outputSha256)
                        Button("Open Raster Recipe…") { saved = raster; preparing = true }
                    }
                    if let vector {
                        status(vector.stale, warnings: vector.warnings)
                        StudioSourceRow("Source", name(vector.request.source))
                        StudioSourceRow("Recipe", StudioSpatialTool.parameters(vector.request))
                        StudioSourceRow("Source snapshot", vector.snapshot)
                        if let sample = vector.sample {
                            StudioSourceRow("Raster", name(sample.options.raster))
                            StudioSourceRow("Raster SHA-256", sample.rasterSha256)
                            StudioGridFacts(source: sample.input, selectedBand: sample.options.band)
                        }
                        Button("Open Recipe…") {
                            let route: TerrainWorkspaceRecipe = vector.sample != nil ? .sampleRaster :
                                vector.request.process != nil ? .vectorTools : vector.request.repair == true ? .repair : .extract
                            controller?.showProcessing(route, sourceID: vector.layer)
                        }
                    }
                    Button("Refresh Source Status") { generation &+= 1 }.disabled(checking)
                        .help("Recheck local inputs without downloading data or replacing a layer")
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .controlSize(.small)
        .sheet(isPresented: $preparing) {
            RasterPreparationSheet(document: document, layerID: layer.id, saved: saved)
        }
        .task(id: key) { await inspect() }
    }

    private func name(_ id: String) -> String {
        document.state.layers.first { $0.id == id }?.name ?? "Unavailable input · \(id)"
    }

    @ViewBuilder private func status(_ stale: Bool, warnings: [String]) -> some View {
        Label(stale ? "Source changed or unavailable" : "Current",
              systemImage: stale ? "exclamationmark.triangle" : "checkmark.circle")
        ForEach(warnings.indices, id: \.self) { Text(warnings[$0]).textSelection(.enabled) }
    }

    private func inspect() async {
        checking = open
        raster = nil
        vector = nil
        message = nil
        guard open else { return }
        let token = key
        let engine = document.engine
        let history = engine.documentLifecycleControl()
        let revision = engine.revision()
        let id = layer.id
        let grid = layer.kind == "raster"
        let result = await Task.detached(priority: .userInitiated) {
            Result<(RasterGridStatus?, DerivedVectorStatus?), Error> {
                if grid {
                    let rows = try CatalogJSON.decode([RasterGridStatus].self, from: engine.preparedRasters())
                    return (rows.first { $0.layer == id }, nil)
                }
                let rows = try CatalogJSON.decode([DerivedVectorStatus].self, from: engine.derivedResults())
                return (nil, rows.first { $0.layer == id })
            }
        }.value
        guard !Task.isCancelled, token == key else { return }
        checking = false
        guard !history.isClosed(), history.incarnationId() == document.engine.documentLifecycleControl().incarnationId(),
              engine.revision() == revision else { message = "The map changed. Refresh the source status."; return }
        do {
            (raster, vector) = try result.get()
            if raster == nil && vector == nil { message = "No saved preparation or vector recipe for this layer." }
        } catch { message = tableErrorMessage(error) }
    }
}
