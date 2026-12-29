// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct RasterPreparationSheet: View {
    let layerID: String
    @State private var model: RasterPreparationModel
    @Environment(\.dismiss) private var dismiss

    init(document: MapDocument, layerID: String) {
        self.layerID = layerID
        _model = State(initialValue: RasterPreparationModel(document: document))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Prepare Raster").font(.title2.bold())
            Text("Create a separate GeoTIFF layer. Crop with the grid edges, mask to a polygon or reproject by changing the target grid.")
                .foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let info = model.info {
                        source(info)
                        RasterGridEditor(model: model)
                            .disabled(model.request.isLoading || model.delivery.isLoading)
                    }
                    saved
                }.padding(.trailing, 8)
            }
            Divider()
            if let plan = model.plan {
                let e = plan.extent
                Text("Grid edges  \(String(e.minX)), \(String(e.maxY))  →  \(String(e.maxX)), \(String(e.minY))")
                Text("Up to \(bytes(plan.outputBytes)) output · \(bytes(plan.temporaryBytes)) temporary space · \(bytes(plan.workingBytes)) tile budget")
            }
            if let report = model.preview { review(report) }
            if let message = model.notice { Text(message).textSelection(.enabled) }
            footer
        }
        .padding(20)
        .frame(width: 680, height: 710)
        .onAppear { model.inspect(layerID); model.refresh() }
        .onChange(of: model.document.state.refreshGeneration) { model.documentRefreshed() }
        .onDisappear { model.retire() }
        .interactiveDismissDisabled(model.delivery.isLoading)
    }

    private func bytes(_ size: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: size), countStyle: .file)
    }

    private func source(_ info: RasterGridInput) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(model.layerName) · EPSG:\(String(info.epsg))").font(.headline)
            ForEach(info.bands, id: \.band) { band in
                let role = band.alpha ? " · Alpha" : (band.masked ? " · Masked" : "")
                Text("Band \(band.band) · \(band.datatype) \(band.unit)\(role) · No data \(band.nodata ?? "unset") · Scale \(String(band.scale)) · Offset \(String(band.offset))")
            }
            Text("All selected bands must be valid. Zero alpha and source masks exclude pixels independently of the display style.")
                .foregroundStyle(.secondary)
        }.font(.callout)
    }

    private var saved: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Saved preparations").font(.headline)
                    Spacer()
                    if model.listing.isLoading { ProgressView().controlSize(.small) }
                    Button("Refresh") { model.refresh() }
                        .disabled(model.listing.isLoading)
                }
                if model.saved.isEmpty && !model.listing.isLoading {
                    Text("No prepared layers yet.").foregroundStyle(.secondary)
                }
                ForEach(model.saved, id: \.layer) { item in
                    HStack {
                        let name = model.document.state.layers.first { $0.id == item.layer }?.name
                        Text(name ?? item.recipe.request.name)
                        Text(item.stale ? "Source changed or unavailable" : "Current").foregroundStyle(.secondary)
                        Spacer()
                        Button("Reuse settings") { model.reuse(item) }
                        Button("Export GeoTIFF…") { chooseFile(item) }
                    }
                    ForEach(item.warnings, id: \.self) { Text($0).font(.callout) }
                }
            }
            .padding(6)
        }.disabled(model.request.isLoading || model.delivery.isLoading)
    }

    private func chooseFile(_ item: RasterGridStatus) {
        let panel = NSSavePanel()
        panel.title = "Export Prepared Raster"
        panel.message = "Choose a new filename. Existing files cannot be replaced."
        panel.allowedContentTypes = [.tiff]
        panel.nameFieldStringValue = "Prepared raster.tif"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.export(item.layer, to: url)
    }

    private func review(_ report: RasterGridReport) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Review · \(report.recipe.validPixels) valid pixels · \(bytes(report.outputBytes))").font(.headline)
            ForEach(report.ranges.indices, id: \.self) { index in
                Text("Output band \(index + 1) · \(report.ranges[index].map { String($0) }.joined(separator: " to "))")
            }
            ForEach(report.warnings, id: \.self) { Text($0) }
        }.font(.callout).textSelection(.enabled)
    }

    private var footer: some View {
        HStack {
            if model.delivery.isLoading {
                ProgressView("Writing GeoTIFF…").controlSize(.small)
            } else if model.request.isLoading {
                if model.plan == nil {
                    ProgressView("Checking grid…").controlSize(.small)
                } else {
                    TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                        ProgressView("Preparing tiles · \(model.progress)%", value: Double(model.progress), total: 100)
                            .frame(width: 210)
                    }
                }
                Button("Stop") { model.discard("Stopped. No layer was added.") }
            } else if model.plan == nil {
                Button("Estimate") { model.estimate() }.disabled(!model.canEstimate)
                if model.info != nil && !model.canEstimate {
                    Text("Check the grid fields, sampling and document lock.").foregroundStyle(.secondary)
                }
            } else {
                Button("Discard") { model.discard() }
                if model.preview == nil {
                    Button("Prepare Preview") { model.run() }
                } else {
                    Button("Add Layer") { if model.apply() { dismiss() } }.disabled(!model.canApply)
                }
            }
            Spacer()
            Button("Close") { dismiss() }.keyboardShortcut(.cancelAction).disabled(model.delivery.isLoading)
        }
    }
}

private struct RasterGridEditor: View {
    @Bindable var model: RasterPreparationModel

    var body: some View {
        GroupBox("Target grid") {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    field("Result name", $model.draft.name)
                    field("Bands in order, separated by commas", $model.draft.bands)
                        .disabled(model.draft.classDatasetID != nil)
                }
                HStack {
                    field("Target EPSG", $model.draft.epsg)
                    field("Left edge (x)", $model.draft.west)
                    field("Top edge (y)", $model.draft.north)
                }
                HStack {
                    field("Pixel width", $model.draft.xStep)
                    field("Pixel height", $model.draft.yStep)
                    field("Columns", $model.draft.columns)
                    field("Rows", $model.draft.rows)
                }
                Text("Use positive pixel sizes in the target CRS. Changing EPSG requires entering the new grid coordinates.")
                    .foregroundStyle(.secondary)
                Text("Polygon mask (optional) · One x, y vertex per line in target coordinates. Omit the closing point.")
                TextEditor(text: $model.draft.polygon).frame(minHeight: 52)
                    .accessibilityLabel("Mask vertices")
            }.padding(6)
        }
        GroupBox("Stored values") {
            VStack(alignment: .leading, spacing: 8) {
                if let edition = model.draft.classDatasetID {
                    Label("Keep the class legend for \(edition)", systemImage: "swatchpalette")
                }
                Toggle("Category codes · nearest sampling, raw values", isOn: $model.draft.categorical)
                    .disabled(model.draft.classDatasetID != nil)
                if !model.draft.categorical {
                    HStack {
                        Picker("Sampling", selection: $model.draft.resampling) {
                            Text("Choose…").tag("")
                            Text("Nearest").tag("nearest")
                            Text("Bilinear").tag("bilinear")
                        }
                        Picker("Scale and offset", selection: $model.draft.scaling) {
                            Text("Preserve tags").tag("preserve")
                            Text("Apply to values").tag("apply")
                        }
                    }
                }
                HStack {
                    Picker("Output type", selection: $model.draft.datatype) {
                        ForEach(["uint8", "int16", "float32", "float64"], id: \.self) { Text($0).tag($0) }
                    }
                    field("Output nodata", $model.draft.nodata)
                    Toggle("Internal mask", isOn: $model.draft.writeMask)
                }
            }.padding(6)
        }
    }

    private func field(_ title: String, _ binding: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.callout)
            TextField(title, text: binding).labelsHidden().accessibilityLabel(Text(title))
        }
    }
}
