// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct RasterSampleOptions: Codable, Equatable, Sendable {
    let raster: String
    let band: UInt32
    let sampling, scaling, prefix, collision: String
}

struct RasterSampleDraft: Equatable {
    var raster = ""
    var band = "1"
    var method = ""
    var scaling = "apply"
    var prefix = "sample"
    var collision = "reject"

    var options: RasterSampleOptions? {
        guard !raster.isEmpty, let number = UInt32(band), number > 0,
              !method.isEmpty, !prefix.isEmpty else { return nil }
        return RasterSampleOptions(raster: raster, band: number, sampling: method,
                                   scaling: scaling, prefix: prefix, collision: collision)
    }
}

struct RasterSampleReport: Decodable, Sendable {
    struct Recipe: Decodable, Sendable {
        let options: RasterSampleOptions
        let rasterSha256: String
        let input: RasterGridInput
        let fields: [String]
    }
    struct Row: Decodable, Sendable {
        let key: String
        let valid: Bool
        let value: Double?
        let reason: String?
    }
    let recipe: Recipe
    let rows: [Row]
    let valid: UInt64
}

struct RasterSampleEditor: View {
    @Bindable var model: DerivedVectorRecipeModel
    @State private var input: RasterGridInput?
    @State private var issue: String?
    @State private var metadata = MetadataRequest()

    var body: some View {
        GroupBox("Raster band") {
            VStack(alignment: .leading, spacing: 8) {
                Picker("Raster", selection: $model.sampling.raster) {
                    Text("Choose a GeoTIFF").tag("")
                    ForEach(model.rasters, id: \.id) { layer in Text(layer.name).tag(layer.id) }
                }
                if model.rasters.isEmpty {
                    Text("Add a local GeoTIFF to the map before sampling.")
                }
                if let issue { Text(issue).textSelection(.enabled) }
                if metadata.isLoading { ProgressView("Checking raster…").controlSize(.small) }
                if let input {
                    Picker("Band", selection: $model.sampling.band) {
                        Text("Choose…").tag("")
                        ForEach(input.bands.filter { !$0.alpha }, id: \.band) { band in
                            Text("Band \(band.band) · \(band.datatype) \(band.unit)").tag(String(band.band))
                        }
                    }
                    Text("Raster CRS  EPSG:\(String(input.epsg))")
                    if let band = input.bands.first(where: { String($0.band) == model.sampling.band }) {
                        Text("Scale \(String(band.scale)) · Offset \(String(band.offset)) · Nodata \(band.nodata ?? "unset")")
                    }
                }
                Picker("Sampling", selection: $model.sampling.method) {
                    Text("Choose…").tag("")
                    Text("Nearest").tag("nearest")
                    Text("Bilinear").tag("bilinear")
                }
                Picker("Band values", selection: $model.sampling.scaling) {
                    Text("Apply scale and offset").tag("apply")
                    Text("Raw values").tag("preserve")
                }
                LabeledContent("Field prefix") {
                    TextField("Field prefix", text: $model.sampling.prefix)
                }
                Picker("Name collision", selection: $model.sampling.collision) {
                    Text("Stop and ask for a new prefix").tag("reject")
                    Text("Add a numeric suffix").tag("suffix")
                }
                Text("Missing measurements stay empty. Bilinear requires every contributing cell. Point Z is ignored and the vertical datum is unknown.")
                    .font(.caption).foregroundStyle(.secondary)
            }.padding(6)
        }
        .onChange(of: model.sampling.raster, initial: true) { loadBand() }
        .onDisappear { metadata.cancel() }
    }

    private func loadBand() {
        metadata.cancel()
        issue = nil
        input = nil
        let id = model.sampling.raster
        guard !id.isEmpty, model.document.terrainRequests.register(metadata) else { return }
        let engine = model.document.engine
        metadata.start(prepare: {
            try CatalogJSON.decode(RasterGridInput.self, from: engine.rasterInputInfo(layerId: id))
        }, apply: { facts in
            input = facts
            if !facts.bands.contains(where: { !$0.alpha && String($0.band) == model.sampling.band }) {
                model.sampling.band = facts.bands.first(where: { !$0.alpha }).map { String($0.band) } ?? ""
            }
        }, failure: { error in
            issue = tableErrorMessage(error)
        })
    }
}

struct RasterSampleReview: View {
    let report: RasterSampleReport

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent("Valid", value: "\(report.valid) of \(report.rows.count)")
            Text(report.recipe.fields.joined(separator: ", ")).font(.caption.monospaced()).textSelection(.enabled)
            DisclosureGroup("Values by key") {
                LazyVStack(alignment: .leading) {
                    ForEach(report.rows, id: \.key) { row in
                        LabeledContent {
                            if row.valid, let value = row.value {
                                Text(String(value))
                            } else {
                                Text((row.reason ?? "missing").replacingOccurrences(of: "_", with: " "))
                                    .foregroundStyle(.secondary)
                            }
                        } label: { Text(row.key) }
                    }
                }.textSelection(.enabled)
            }
            DisclosureGroup("Raster snapshot") {
                Text(report.recipe.rasterSha256).font(.caption.monospaced()).textSelection(.enabled)
            }
        }
    }
}
