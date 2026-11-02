// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct RasterPointSamplesForm: View {
    @Bindable var model: PointSamplesModel
    private func binding<T: Equatable>(_ value: Binding<T>) -> Binding<T> {
        Binding(get: { value.wrappedValue }, set: { next in
            guard value.wrappedValue != next else { return }
            model.invalidate()
            value.wrappedValue = next
        })
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Result", selection: Binding(get: { model.savedID }, set: { model.choose($0) })) {
                Text("New sampled layer").tag("")
                ForEach(model.saved) { Text($0.name).tag($0.id) }
            }
            Picker("Raster source", selection: binding($model.raster)) {
                if model.raster == nil { Text("Choose a raster band source").tag(PreparationInput?.none) }
                if let raster = model.raster, !model.choices.contains(where: { $0.input == raster }) {
                    Text("Unavailable raster source").tag(Optional(raster))
                }
                ForEach(model.choices) { Text($0.name).tag(Optional($0.input)) }
            }.disabled(!model.savedID.isEmpty)
            TextField("Band number", value: binding($model.options.band), format: .number.grouping(.never))
            Picker("Sampling", selection: binding($model.options.method)) {
                Text("Nearest cell").tag("nearest")
                Text("Bilinear").tag("bilinear")
            }
            Picker("Band values", selection: binding($model.options.values)) {
                Text("Apply scale and offset").tag("apply_scale_offset")
                Text("Preserve raw samples").tag("preserve_raw")
            }
            Picker("Alpha", selection: binding($model.options.alpha)) {
                Text("Keep separate").tag("separate")
                Text("Use as coverage").tag("coverage")
            }
            Divider()
            Text("Inspect a coordinate").font(.headline)
            TextField("Point CRS", text: binding($model.coordinateCRS))
            TextField("X / longitude", text: binding($model.x))
            TextField("Y / latitude", text: binding($model.y))
            Button("Inspect Point") { model.inspect() }.disabled(model.busy || model.raster == nil)
            Divider()
            Text("Sample a point layer").font(.headline)
            Picker("Point features", selection: Binding(get: { model.pointID }, set: { model.loadKeys($0) })) {
                if model.pointID.isEmpty { Text("Choose a point layer").tag("") }
                if !model.pointID.isEmpty && !model.document.state.layers.contains(where: { $0.id == model.pointID }) {
                    Text("Removed point layer").tag(model.pointID)
                }
                ForEach(model.document.state.layers.filter { $0.kind == "vector" }, id: \.id) { Text($0.name).tag($0.id) }
            }.disabled(!model.savedID.isEmpty)
            Picker("Stable identifier", selection: binding($model.key)) {
                if !model.keys.contains(model.key) { Text(model.key.isEmpty ? "Choose an attribute" : model.key).tag(model.key) }
                ForEach(model.keys, id: \.self) { Text($0).tag($0) }
            }.disabled(!model.savedID.isEmpty)
            TextField("Result name", text: binding($model.name))
            TextField("Sample field prefix", text: binding($model.fields.prefix))
            Picker("Conflicting fields", selection: binding($model.fields.collision)) {
                Text("Refuse").tag("refuse")
                Text("Number the prefix").tag("numbered_prefix")
            }
            HStack {
                Button("Run") { model.run() }.disabled(!model.canPrepare)
                if model.busy { Button("Stop") { model.invalidate() } }
            }
            if !model.sourceStatus.isEmpty { Text(model.sourceStatus).font(.callout) }
            if !model.message.isEmpty { Text(model.message).textSelection(.enabled) }
        }
        .frame(width: 330, alignment: .leading)
    }
}

struct PointSamplesReview: View {
    @Bindable var model: PointSamplesModel
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let read = model.read {
                Text("Coordinate sample").font(.headline)
                if let first = read.values.first {
                    if let value = first.value {
                        Text(value.formatted(.number.precision(.significantDigits(1...12)))).font(.title3)
                    } else { Text(first.reason?.replacingOccurrences(of: "_", with: " ") ?? "Missing sample") }
                }
                if let evidence = read.evidence { evidenceView(evidence) }
                ForEach(read.warnings, id: \.self) { Text($0) }
            }
            if let data = model.descriptor {
                Text(model.preview == nil ? "Saved sampled layer" : "Review sampled attributes").font(.headline)
                let record = data.recipe.parameters.record
                Text("\(record.counts.valid) valid samples")
                ForEach(record.counts.missing.keys.sorted(), id: \.self) { reason in
                    Text("\(record.counts.missing[reason] ?? 0) · \(reason.replacingOccurrences(of: "_", with: " "))")
                }
                evidenceView(record.evidence)
            }
            if let preview = model.preview {
                Text("\(preview.delta.added) added · \(preview.delta.removed) removed · \(preview.delta.changed) changed · \(preview.delta.unchanged) unchanged")
                ForEach(preview.result.warnings, id: \.self) { Text($0) }
                if preview.requires_review {
                    Text("This refresh affects manual labels or representation edits. Resolve them first or create a separate result.")
                }
                Button(model.savedID.isEmpty ? "Add to Map" : "Refresh Result") { model.accept() }
                    .disabled(preview.requires_review || model.document.isLocked)
                Button("Discard Preview") { model.invalidate() }
            }
            if model.read == nil && model.descriptor == nil {
                Text("Inspect a coordinate or run the point-layer recipe to review the sampled band.")
            }
        }
    }
    @ViewBuilder private func evidenceView(_ e: SampleEvidence) -> some View {
        Text("Band \(e.sampling.band) · \(e.sampling.method.capitalized) · \(e.band.units.isEmpty ? "unknown unit" : e.band.units)")
        Text("Scale \(e.band.scale.formatted()) · offset \(e.band.offset.formatted())")
        Text("Vertical reference · " + (e.vertical_reference.name ?? "Unknown"))
        Text("Point CRS \(e.points_crs.text) · raster CRS \(e.raster_crs.text)")
            .lineLimit(2)
        DisclosureGroup("Coordinate operation and source") {
            Text(e.points_crs.text).textSelection(.enabled)
            Text(e.raster_crs.text).textSelection(.enabled)
            Text(e.operation.pipeline).textSelection(.enabled)
            Text(e.source_sha256).font(.caption.monospaced()).textSelection(.enabled)
        }
    }
}
