// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

private struct DataExportSheet: View {
    @Bindable var model: DataExportModel

    private var busy: Bool { model.request.isLoading || model.publishing }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Export Geographic Data").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text("Stored feature coordinates exclude style and displacement. Review row counts, coordinates and fields before export.")
            if model.draft.format == "csv", model.draft.csv == "attributes" {
                Label("Attributes only. This CSV omits geometry.", systemImage: "tablecells")
                    .foregroundStyle(.secondary)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    options.disabled(busy)
                    ForEach($model.draft.layers) { $layer in
                        Divider()
                        DataExportLayerEditor(layer: $layer).disabled(busy)
                    }
                    if let report = model.review {
                        Divider()
                        DataExportSummary(report: report)
                        Toggle("I reviewed the fields and warnings", isOn: $model.accepted).disabled(busy)
                    }
                    if let message = model.message {
                        Text(message).foregroundStyle(.red).textSelection(.enabled)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4)
            }
            HStack {
                if busy {
                    ProgressView(model.publishing ? "Publishing…" : model.staging ? "Writing a private copy…" : "Inspecting…")
                        .controlSize(.small)
                }
                Spacer()
                Button("Cancel") { model.cancel(); model.host?.dismiss(nil) }
                    .keyboardShortcut(.cancelAction).disabled(model.publishing)
                Button("Review") { model.preview() }.disabled(busy || model.draft.layers.isEmpty)
                Button("Export…") { model.saveAs() }.keyboardShortcut(.defaultAction)
                    .disabled(busy || model.review == nil || !model.accepted)
            }
        }
        .frame(width: 604, height: max(280, min(556, (model.document.windowForSheet?.contentLayoutRect.height ?? 650) - 104)))
        .padding(20)
        .onAppear { model.load() }
        .onDisappear { model.cancel() }
        .interactiveDismissDisabled(model.publishing)
    }

    @ViewBuilder private var options: some View {
        if model.draft.layers.count > 1 {
            Text("GeoPackage · \(model.draft.layers.count) tables").font(.headline)
            Text("Select one layer in the sidebar for GeoJSON or CSV.").foregroundStyle(.secondary)
        } else {
            Picker("Format", selection: $model.draft.format) {
                Text("GeoPackage").tag("geopackage")
                Text("GeoJSON").tag("geojson")
                Text("CSV").tag("csv")
            }.pickerStyle(.segmented)
        }
        if model.draft.format == "csv" {
            Picker("Coordinates", selection: $model.draft.csv) {
                Text("Attributes only").tag("attributes")
                Text("Point X and Y").tag("xy")
                Text("Well-known text").tag("wkt")
            }
        }
        if model.draft.allowsTarget {
            TextField("Output CRS", text: $model.draft.target,
                      prompt: Text("Keep each source CRS or enter EPSG:3857"))
        } else if model.draft.format == "geojson" {
            Text("GeoJSON uses WGS 84 longitude and latitude.").font(.caption)
        }
        Toggle("Allow removal of Z and M dimensions", isOn: $model.draft.discardZm)
    }
}

private struct DataExportLayerEditor: View {
    @Binding var layer: DataExportDraft.Layer
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("\(layer.title) · ^[\(layer.count) source row](inflect: true)").font(.headline)
            Text(layer.ids.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?
                "All rows requested" : "Only the listed feature IDs. Review to verify the count.")
                .foregroundStyle(.secondary)
            TextField("Output name", text: $layer.name)
            TextField("Row IDs", text: $layer.ids, prompt: Text("All rows"))
            Text("Use comma-separated feature IDs or leave blank for all rows.").font(.caption)
            DisclosureGroup("Fields and output names (\(layer.columns.filter(\.include).count) selected)") {
                ForEach($layer.columns) { $column in
                    HStack {
                        Toggle(column.source, isOn: $column.include)
                        Text(column.type).font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        TextField("Output name for \(column.source)", text: $column.name)
                            .labelsHidden().frame(width: 200).disabled(!column.include)
                    }
                }
            }
        }
    }
}

private struct DataExportSummary: View {
    let report: DataExportReview
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Export review · \(report.encoding)").font(.headline)
            Text("Document revision \(report.revision) · Data revision \(report.dataRevision)").font(.caption)
            ForEach(report.layers, id: \.layerId) { layer in
                Text("\(layer.name) · ^[\(layer.rows) row](inflect: true) · \(layer.derived ? "Derived" : "Source")").bold()
                Text("\(layer.sourceCrs ?? "No coordinates") → \(layer.targetCrs ?? "No coordinates")")
                if let operation = layer.operation {
                    DisclosureGroup("Coordinate operation") {
                        Text(operation.pipeline).font(.caption.monospaced())
                        if let accuracy = operation.accuracyM { Text("Published accuracy \(accuracy) m") }
                    }
                }
                if !layer.families.isEmpty { Text(layer.families.joined(separator: ", ")) }
                Text("\(layer.nullGeometry) null geometries · \(layer.zRows) with Z · \(layer.mRows) with M")
                DisclosureGroup("Output fields (\(layer.fields.count))") {
                    ForEach(layer.fields, id: \.source) { field in
                        Text("\(field.source) (\(field.sourceType)) → \(field.name) (\(field.outputType)) · \(field.nulls) nulls")
                            .font(.caption)
                    }
                }
                if !layer.omitted.isEmpty { Text("Omitted fields · \(layer.omitted.joined(separator: ", "))") }
                ForEach(layer.warnings, id: \.self) { Text($0) }
            }
            ForEach(report.warnings, id: \.self) { warning in
                Label(warning, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
            }
        }.textSelection(.enabled)
    }
}

extension MapDocument {
    @IBAction func exportGeographicData(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let model = DataExportModel(document: self)
        let sheet = NSHostingController(rootView: DataExportSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
