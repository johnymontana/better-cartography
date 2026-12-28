// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct DerivedVectorRecipeForm: View {
    @Bindable var model: DerivedVectorRecipeModel
    @State private var locked = false
    private var document: MapDocument { model.document }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(model.sampleMode ? "Read a local raster at up to 4,096 stored point positions. Review values and gaps before adding the attributes to a new layer." : model.processMode ? "Prepare a separate layer in a projected coordinate system. Use one geometry family per input. Review geometry repairs first." : model.repairMode
                ? "Inspect a local layer, then preview a separate repaired copy. MakeValid repairs invalid 2D lines and polygons. It leaves coverage gaps, overlaps and missing geometries for review."
                : "Copy features from a local vector layer. Keep the source and its coordinate system unchanged.")
                .foregroundStyle(.secondary)
            HStack {
                Picker("Recipe", selection: $model.resultID) {
                    Text(model.sampleMode ? "New samples" : model.processMode ? "New operation" : model.repairMode ? "New repair" : "New extract").tag("")
                    if !model.resultID.isEmpty && model.selected == nil {
                        Text("Saved recipe").tag(model.resultID)
                    }
                    ForEach(model.saved, id: \.layer) { result in
                        Text(model.layerName(result.layer) + (result.stale ? " · Out of date" : ""))
                            .tag(result.layer)
                    }
                }
                Button("Refresh") { model.refresh() }
                    .help("Compare the saved results with their sources")
                    .disabled(model.listing.isLoading || model.request.isLoading || model.plan != nil)
            }
            if model.listing.isLoading {
                ProgressView("Checking saved results…").controlSize(.small)
            } else if let error = model.listingError {
                Text(error).textSelection(.enabled)
            } else if let status = model.selected {
                lineage(status)
            } else if model.resultID.isEmpty {
                newRecipe
                if model.sampleMode { RasterSampleEditor(model: model) }
                if model.processMode {
                    SpatialProcessForm(model: model, options: $model.spatial)
                }
            } else {
                Text("This result is no longer available. Choose another recipe.")
            }

            if model.repairMode, model.plan == nil {
                GeometryCheckSettings(model: model)
            }
            if locked { Text("Unlock the document to run this recipe.") }
            if let notice = model.notice {
                Text(notice).textSelection(.enabled)
            }
            if model.request.isLoading {
                HStack {
                    ProgressView(model.plan == nil ? "Inspecting source…" : "Preparing the result locally…")
                        .controlSize(.small)
                    Button("Stop") { model.discard("Stopped. No changes were made to the map.") }
                }
            } else if model.plan == nil {
                Button(model.repairMode ? "Estimate Repair" : "Estimate") { model.estimate() }.disabled(locked || !model.canEstimate)
            } else if model.preview == nil {
                HStack {
                    Button(model.repairMode ? "Preview Repair" : "Run") { model.run() }.disabled(locked)
                    Button("Discard") { model.discard() }
                }
            } else {
                Text("Review the staged result in Recipe results before adding it to the map.")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: 470, alignment: .leading)
        .onChange(of: document.state.refreshGeneration) { model.documentRefreshed() }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { value in
            locked = value
            if value { model.discard() }
        }
    }

    private var newRecipe: some View {
        GroupBox("Input and selection") {
            VStack(alignment: .leading, spacing: 10) {
                Picker("Source layer", selection: $model.sourceID) {
                    if model.sourceID.isEmpty { Text("Choose a layer").tag("") }
                    if !model.sourceID.isEmpty && !model.sources.contains(where: { $0.id == model.sourceID }) {
                        Text("Missing source").tag(model.sourceID)
                    }
                    ForEach(model.sources, id: \.id) { layer in
                        Text(layer.name).tag(layer.id)
                    }
                }
                if model.sources.isEmpty {
                    Text("Import a local vector dataset to begin.").font(.callout)
                } else {
                    let columns = document.state.schemas.columns[model.sourceID] ?? []
                    Picker("Stable key", selection: $model.keyColumn) {
                        Text("Choose a column").tag("")
                        if !model.keyColumn.isEmpty && !columns.contains(where: { $0.name == model.keyColumn }) {
                            Text(model.keyColumn).tag(model.keyColumn)
                        }
                        ForEach(columns, id: \.name) { column in
                            Text("\(column.name) · \(column.dataType)").tag(column.name)
                        }
                    }
                    Text("Use a unique integer or text value for every feature. Keys connect the same features on later runs.")
                        .font(.caption).foregroundStyle(.secondary)
                    Picker("Features", selection: $model.useKeys) {
                        Text("All features").tag(false)
                        Text("Listed keys").tag(true)
                    }.pickerStyle(.segmented)
                    if model.useKeys {
                        Text("Enter one exact key per line. Spaces are preserved.").font(.caption)
                        TextEditor(text: $model.keys)
                            .font(.body.monospaced()).frame(height: 90)
                            .accessibilityLabel("Feature keys, one per line")
                            .overlay(RoundedRectangle(cornerRadius: 4).stroke(Color(nsColor: .separatorColor)))
                    }
                    LabeledContent("Output layer") {
                        TextField("Output layer", text: $model.name)
                    }
                }
            }.padding(6)
        }
        .onChange(of: model.sourceID, initial: true) { loadColumns() }
        .onChange(of: document.state.schemas.generation) { loadColumns() }
    }

    private func loadColumns() {
        if !model.sourceID.isEmpty {
            document.state.schemas.load(model.sourceID, engine: document.engine)
        }
    }

    private func lineage(_ status: DerivedVectorStatus) -> some View {
        GroupBox(model.sampleMode ? "Saved point samples" : model.processMode ? "Saved operation" : model.repairMode ? "Saved geometry repair" : "Saved extract") {
            VStack(alignment: .leading, spacing: 8) {
                Label(status.stale ? "Out of date" : "Up to date",
                      systemImage: status.stale ? "exclamationmark.triangle" : "checkmark.circle")
                LabeledContent("Source", value: model.layerName(status.request.source))
                LabeledContent("Stable key", value: status.request.keyColumn)
                if let keys = status.request.keys {
                    DisclosureGroup("\(keys.count.formatted()) listed keys") {
                        Text(keys.joined(separator: "\n")).font(.body.monospaced()).textSelection(.enabled)
                    }
                } else {
                    LabeledContent("Selection", value: "All features")
                }
                LabeledContent("Features", value: status.rows.formatted())
                LabeledContent("Output CRS", value: status.crs)
                if let sample = status.request.sample {
                    LabeledContent("Raster", value: model.layerName(sample.raster))
                    LabeledContent("Band", value: String(sample.band))
                    LabeledContent("Sampling", value: sample.sampling)
                    LabeledContent("Scaling", value: sample.scaling)
                    LabeledContent("Prefix", value: sample.prefix)
                    LabeledContent("Collisions", value: sample.collision)
                    if let saved = status.sample {
                        LabeledContent("Fields", value: saved.fields.joined(separator: ", "))
                        DisclosureGroup("Saved raster snapshot") {
                            Text(saved.rasterSha256).font(.caption.monospaced()).textSelection(.enabled)
                        }
                    }
                }
                if let process = status.request.process {
                    LabeledContent("Operation", value: process.operation.kind.capitalized)
                    if let other = process.operation.other {
                        LabeledContent("Second layer", value: model.layerName(other.layer))
                        LabeledContent("Second key", value: other.keyColumn)
                    }
                    DisclosureGroup("Saved parameters") {
                        Text((try? CatalogJSON.encodeText(process)) ?? "").font(.caption.monospaced()).textSelection(.enabled)
                    }
                }
                DisclosureGroup("Recipe version \(status.version) · Source snapshot") {
                    Text(status.snapshot).font(.caption.monospaced()).textSelection(.enabled)
                }
                ForEach(status.warnings.indices, id: \.self) { i in Text(status.warnings[i]) }
                Text("Rerun from the source using these saved inputs. The previous layer stays in the map until you choose Replace.")
                    .font(.callout)
            }.padding(6)
        }
    }
}

struct DerivedVectorRecipeResults: View {
    let model: DerivedVectorRecipeModel
    let onApplied: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            if let report = model.preview {
                Text(model.sampleMode ? "Point samples" : model.processMode ? "Staged result" : model.repairMode ? "Staged repair" : "Staged extract").font(.headline)
                if let sample = report.sample { RasterSampleReview(report: sample) }
                if let details = report.process {
                    LabeledContent("Source revision", value: report.revision.formatted())
                    SpatialReviewView(details: details)
                    if let matches = details.location {
                        LocationPreview(details: matches)
                        Button("Select Matched Features on Map") { model.selectMatches() }
                            .disabled(matches.selectedRowIds.isEmpty)
                    }
                }
                if let repair = report.repair { GeometryChanges(review: repair) }
                LabeledContent("Source features", value: report.sourceRows.formatted())
                LabeledContent("Output features", value: report.rows.formatted())
                LabeledContent("Estimated size", value: bytes(report.estimatedBytes))
                LabeledContent("CRS", value: report.crs)
                if report.request.replace != nil {
                    Divider()
                    Text("Changes on replacement").font(.headline)
                    LabeledContent("Added", value: report.added.formatted())
                    LabeledContent("Removed", value: report.removed.formatted())
                    LabeledContent("Changed", value: report.changed.formatted())
                    LabeledContent("Schema", value: report.schemaChanged ? "Changed" : "Unchanged")
                    LabeledContent("Affected labels", value: report.affectedLabels.formatted())
                    LabeledContent("Affected overrides", value: report.affectedOverrides.formatted())
                }
                DisclosureGroup("Operation and review snapshot") {
                    Text(report.operationId).textSelection(.enabled)
                    Text(report.snapshot).textSelection(.enabled)
                }.font(.caption)
                if !report.warnings.isEmpty {
                    Text("Warnings").font(.headline)
                    ForEach(report.warnings.indices, id: \.self) { i in Text(report.warnings[i]).textSelection(.enabled) }
                }
                if !report.conflicts.isEmpty {
                    Label("Resolve conflicts before continuing", systemImage: "exclamationmark.triangle")
                    ForEach(report.conflicts.indices, id: \.self) { i in Text(report.conflicts[i]).textSelection(.enabled) }
                }
                HStack {
                    Button(report.request.replace == nil ? "Discard" : "Keep Previous") { model.discard() }
                    Button(report.request.replace == nil ? "Add to Map" : "Replace") {
                        if model.apply() { onApplied() }
                    }.disabled(!model.canApply)
                }
            } else if let inspection = model.inspection {
                GeometryCheckResults(model: model, inspection: inspection)
            } else if let plan = model.plan {
                Text("Estimate").font(.headline)
                LabeledContent("Source features", value: plan.sourceRows.formatted())
                LabeledContent("Up to", value: "\(plan.maximumRows.formatted()) features")
                LabeledContent("Output limit", value: bytes(plan.maxOutputBytes))
                LabeledContent("Output CRS", value: plan.crs)
                Text("Run prepares a private result. Review the actual counts before publishing it.")
            } else {
                Text(model.sampleMode ? "Choose a point layer, stable key, raster band and sampling method, then estimate." : model.processMode ? "Choose the inputs, operation and projected EPSG code, then estimate the result." : model.repairMode
                     ? "Choose the source and a stable key, then check geometry or estimate a repair."
                     : "Choose the source and a stable key, then estimate the extract.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func bytes(_ count: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: count), countStyle: .file)
    }
}
