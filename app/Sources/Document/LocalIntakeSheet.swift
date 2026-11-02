// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

struct LocalIntakeSheet: View {
    @Bindable var model: LocalIntakeModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Import Local Data").font(.title2.bold())
            HStack {
                Button("Choose Source…") { model.choose(scratchDirectory: false) }
                Text(model.input?.lastPathComponent ?? "No source chosen").textSelection(.enabled)
            }
            HStack {
                Button("Working Folder…") { model.choose(scratchDirectory: true) }
                Text(model.scratch?.path ?? "System temporary folder").lineLimit(2).textSelection(.enabled)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    DisclosureGroup("Supported formats and limits") {
                        Text(model.matrixVersion)
                        ForEach(model.availableFormats, id: \.self) { Text($0) }
                    }
                    if !model.records.isEmpty {
                        DisclosureGroup("Imported sources in this map (\(model.records.count))") {
                            ForEach(model.records, id: \.self) { Text($0).textSelection(.enabled) }
                        }
                    }
                    WorkbookRefreshControls(model: model)
                    if let report = model.report {
                        Text("\(report.container.path) · \(report.container.bytes) bytes").font(.headline)
                        Text("Source SHA-256 \(report.container.sha256)").font(.caption.monospaced()).textSelection(.enabled)
                        DisclosureGroup("Source members (\(report.members.count))") {
                            ForEach(report.members, id: \.path) { m in
                                Text("\(m.path) · \(m.bytes) bytes · SHA-256 \(m.sha256)").font(.caption).textSelection(.enabled)
                            }
                        }
                        ForEach(report.datasets, id: \.member) { dataset in
                            ForEach(dataset.diagnostics, id: \.self) { warning in
                                Text("\(dataset.member) · \(warning)").foregroundStyle(.secondary).textSelection(.enabled)
                            }
                        }
                        TextField("Import name", text: $model.name)
                        ForEach($model.drafts) { $draft in IntakeOutputForm(draft: $draft, previewRange: { model.previewRange(draft.id) }) }
                    }
                    ForEach(model.reviewText, id: \.self) { Text($0).fontWeight(.medium) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, 8)
                .disabled(model.working || model.canApply)
            }
            .frame(minHeight: 160)
            HStack {
                if model.working { ProgressView().controlSize(.small) }
                Text(model.status).textSelection(.enabled)
            }
            Divider()
            HStack {
                Button("Cancel") { model.stop(); model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
                if model.working { Button("Stop") { model.stop() } }
                Spacer()
                Button("Inspect Source") { model.inspect() }.disabled(model.input == nil || model.working)
                Button("Prepare") { model.prepare() }.disabled(model.report == nil || model.working || model.canApply || !model.drafts.contains(where: \.selected))
                Button("Add to Map") { model.add() }.keyboardShortcut(.defaultAction).disabled(!model.canApply)
            }
        }
        .padding(20)
        .frame(minWidth: 560, idealWidth: 690, minHeight: 380, idealHeight: 560)
        .onDisappear { model.stop() }
    }
}

private struct IntakeOutputForm: View {
    @Binding var draft: IntakeOutputDraft
    let previewRange: () -> Void
    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Toggle("Include \(draft.member) · \(draft.table?.name ?? "raster")", isOn: $draft.selected)
                Text("Source driver \(draft.driver)").font(.caption)
                if let table = draft.table {
                    Text("Records \(table.featureCount.map(String.init) ?? "counted during preparation")")
                    if let encoding = table.encoding { Text("Source encoding \(encoding)") }
                    ForEach(table.geometries, id: \.name) { g in
                        Text("\(g.family), Z \(g.hasZ ? "present" : "absent"), M \(g.hasM ? "present" : "absent"). CRS \(g.crs?.label ?? "undeclared"). Units \(g.crs?.horizontalUnit ?? "undeclared").")
                    }
                    ForEach(table.warnings, id: \.self) { Text($0).foregroundStyle(.secondary) }
                }
                if let raster = draft.raster {
                    Text("Raster \(raster.size.map(String.init).joined(separator: " × ")) · \(raster.layout ?? "image")")
                    Text("Affine transform \(raster.transform?.map { String($0) }.joined(separator: ", ") ?? "absent")").textSelection(.enabled)
                    Text("Raster CRS \(raster.crs?.label ?? "undeclared"). Units \(raster.crs?.horizontalUnit ?? "undeclared").")
                    DisclosureGroup("Source bands (\(raster.bands.count))") {
                        ForEach(raster.bands, id: \.number) { b in
                            Text("Band \(b.number), \(b.dataType), \(b.colorInterpretation), units \(b.unit.isEmpty ? "undeclared" : b.unit), NoData \(b.noData ?? "unset"), scale \(b.scale ?? 1), offset \(b.offset ?? 0)")
                        }
                    }
                }
                if draft.selected {
                    TextField("Output name", text: $draft.name)
                    if draft.isDelimited || draft.rangeSettings.worksheet {
                        TableRangeControls(draft: $draft, preview: previewRange)
                    }
                    if let table = draft.table {
                        Picker("Geometry", selection: $draft.mapping) {
                            ForEach(IntakeOutputDraft.Mapping.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                        }
                        if draft.mapping == .xy {
                            coordinate("X column", $draft.x, table)
                            coordinate("Y column", $draft.y, table)
                        }
                        DisclosureGroup("Select fields and storage policy (\(table.fields.count))") {
                            ForEach(table.fields.indices, id: \.self) { i in
                                let field = table.fields[i]
                                Picker("\(field.name) · \(field.dataType)\(field.primaryIdentifier ? " · primary identifier" : "")\(field.nullable ? " · nullable" : "")", selection: $draft.fields[i]) {
                                    ForEach(IntakeOutputDraft.FieldPolicy.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                                }
                            }
                        }
                    } else {
                        TextField("Source band numbers in output order", text: $draft.bandList)
                        Toggle("Numeric band display", isOn: $draft.numericBands)
                        if draft.numericBands { Text("The first selected band displays as gray. Numeric samples, units and NoData are preserved.").font(.caption) }
                    }
                    if draft.needsCRS { TextField("Assign source CRS (EPSG code or WKT)", text: $draft.assignedCRS) }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
    private func coordinate(_ title: String, _ field: Binding<String>, _ table: IntakeSourceReport.Table) -> some View {
        Picker(title, selection: field) {
            Text("Choose field").tag("")
            ForEach(table.fields, id: \.name) { Text($0.name).tag($0.name) }
        }
    }
}

extension MapDocument {
    @IBAction func showLocalIntake(_ sender: Any?) { presentLocalIntake(input: nil) }
    func presentLocalIntake(input: URL?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let model = LocalIntakeModel(document: self, input: input)
        let sheet = NSHostingController(rootView: LocalIntakeSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
