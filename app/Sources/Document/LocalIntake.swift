// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct LocalInspection: Decodable {
    let sheet: TablePreview?
    let version: Int
    let digest: String
    let bytes: UInt64
    let layers: [Layer]
    let kml: [KMLMapping]?

    struct Field: Decodable {
        let name, sourceType: String
        let suggested: String?
    }

    struct Layer: Decodable {
        let index: Int
        let name, driver: String
        let rows: UInt64
        let geometry, crs, units: String?
        let fields: [Field]
        let bands, warnings: [String]
        let blocked: String?
    }
}

/// The sheet can keep a row alive while inspecting a new file snapshot.
/// A retained control always edits its original draft and matching fields.
@Observable final class LocalSelectionDraft: Identifiable {
    let layer: LocalInspection.Layer
    var parquet = ParquetDraft()
    var include: Bool
    var policies: [String]
    var crs = ""
    var x = ""
    var y = ""
    var accepted = false

    init(layer: LocalInspection.Layer) {
        self.layer = layer
        include = layer.blocked == nil && layer.index == 0
        policies = layer.fields.map { $0.name.lowercased() == "geom" ? "" : $0.suggested ?? "" }
    }

    struct Field: Encodable {
        let name, policy: String
    }

    struct Choice: Encodable {
        let parquet: ParquetDraft.Read?
        let sheet: TableOptions?
        let index: Int
        let fields: [Field]
        let missingCrs, x, y: String?
        let acceptWarnings: Bool
    }

    func choice(for layer: LocalInspection.Layer, sheet: TableOptions? = nil) -> Choice? {
        guard include else { return nil }
        let fields = zip(layer.fields, policies).compactMap { field, type in
            type.isEmpty ? nil : Field(name: field.name, policy: type)
        }
        let definition = crs.trimmingCharacters(in: .whitespacesAndNewlines)
        return Choice(parquet: parquet.read, sheet: sheet, index: layer.index, fields: fields,
                      missingCrs: definition.isEmpty ? nil : definition,
                      x: x.isEmpty ? nil : x, y: y.isEmpty ? nil : y, acceptWarnings: accepted)
    }
}

@MainActor @Observable
final class LocalIntakeModel {
    let document: MapDocument
    let path: URL
    let owner: DocumentLifecycleControl
    private let catalogAccess: CatalogFolderAccess?
    let request = MetadataRequest()
    @ObservationIgnored weak var host: NSViewController?
    @ObservationIgnored var reviewIsCurrent: (() -> Bool)?
    @ObservationIgnored var published: ((String) -> Void)?
    var message: String?
    var revisionPreview: ParquetReview?
    var isParquet: Bool { ["parquet", "geoparquet"].contains(path.pathExtension.lowercased()) }
    private(set) var report: LocalInspection?
    private(set) var imports: [KMLImport] = []
    var refreshGroup = ""
    var prior: KMLImport? { imports.first { $0.target.group == refreshGroup } }
    var drafts: [LocalSelectionDraft] = []
    var table = TableReaderForm()
    var inspectedForm = TableReaderForm()
    var worksheets: [String] = []
    var join = JoinDraft()
    var joinResult: SheetJoinResult?
    let destination: String?
    var isWorkbook: Bool { path.pathExtension.lowercased() == "xlsx" }
    var isTable: Bool { isWorkbook || ["csv", "tsv"].contains(path.pathExtension.lowercased()) }

    init(document: MapDocument, path: URL, catalogAccess: CatalogFolderAccess? = nil) {
        self.catalogAccess = catalogAccess
        self.document = document
        self.path = path
        destination = document.state.selectedLayerID
        owner = document.engine.documentLifecycleControl()
    }

    @discardableResult
    func inspect() -> Task<Void, Never> {
        message = nil
        joinResult = nil
        report = nil
        revisionPreview = nil
        drafts = []
        imports = []
        refreshGroup = ""
        let engine = document.engine
        let job = engine.localInspector(path: path.path)
        let isKML = ["kml", "kmz"].contains(path.pathExtension.lowercased())
        let form = table
        let workbook = isWorkbook
        let tableSource = isTable
        return request.start(cancelPreparation: { job.cancel() }, prepare: {
            if tableSource {
                let options = try form.options(workbook: workbook)
                return (try job.inspectSheet(options: CatalogJSON.encodeText(options)), "[]")
            }
            let text = try job.inspect()
            let saved: String
            if isKML { saved = try engine.kmlImports() } else { saved = "[]" }
            return (text, saved)
        }, apply: { [self] payload in
            let read = try CatalogJSON.decode(LocalInspection.self, from: payload.0)
            imports = try CatalogJSON.decode([KMLImport].self, from: payload.1)
            if let preview = read.sheet {
                worksheets = preview.worksheets
                table.worksheet = preview.options.worksheet ?? ""
                inspectedForm = table
            }
            drafts = read.layers.map(LocalSelectionDraft.init(layer:))
            if isParquet || reviewIsCurrent != nil, drafts.count > 1 {
                for index in drafts.indices { drafts[index].include = false }
            }
            report = read
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }

    func choices(_ report: LocalInspection) -> IntakeSelection {
        let layers = zip(report.layers, drafts).compactMap { $1.choice(for: $0, sheet: report.sheet?.options) }
        return IntakeSelection(refresh: prior?.target, version: report.version, digest: report.digest, layers: layers)
    }

    func selection(_ report: LocalInspection) throws -> String {
        try CatalogJSON.encodeText(choices(report))
    }

    @discardableResult
    func add() -> Task<Void, Never>? {
        guard let report, !request.isLoading, table == inspectedForm else { return nil }
        do {
            message = nil
            let input = try revisionPreview?.selection ?? selection(report)
            let job = try document.engine.localImport(path: path.path, selectionJson: input)
            return request.start(cancelPreparation: { job.cancel() }, prepare: {
                try job.prepare()
            }, apply: { [self] _ in
                guard reviewIsCurrent?() != false else {
                    message = "The map or conversation changed. Review the file again."
                    return
                }
                var id: String?
                let title = prior == nil ? "Import Local Data" : "Refresh KML"
                let changed = document.performScopedEngineEdit(title, changesSchema: true,
                    expectedHistory: owner, onError: { [self] in message = tableErrorMessage($0) }) { engine, admission in
                        id = try engine.publishLocalNative(admission: admission, job: job)
                        return true
                    }
                if changed, let id {
                    document.state.selectedLayerIDs = [id]
                    published?(id)
                    host?.dismiss(nil)
                }
            }, failure: { [self] error in message = tableErrorMessage(error) })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }
}

private struct IntakeLayerView: View {
    let layer: LocalInspection.Layer
    @Bindable var draft: LocalSelectionDraft
    let mapping: KMLMapping?

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            Toggle(layer.name, isOn: $draft.include).font(.headline).disabled(layer.blocked != nil)
            Text("\(layer.driver) · \(layer.geometry ?? "Attribute table") · \(layer.rows) rows")
            if let crs = layer.crs {
                Text("\(crs) · \(layer.units ?? "Unknown units")").textSelection(.enabled).font(.caption)
            } else if layer.geometry != nil {
                Text("No coordinate system declared.").foregroundStyle(.secondary)
            }
            if let reason = layer.blocked { Text(reason).foregroundStyle(.red) }
            if draft.include {
                if let mapping { KMLDetails(mapping: mapping) }
                ForEach(layer.bands.indices, id: \.self) { i in Text(layer.bands[i]) }
                if layer.geometry == nil {
                    coordinates
                    Text("For points choose X (longitude or easting), Y (latitude or northing) and the source CRS. Without coordinates the table needs a join to appear on the map.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if layer.driver == "DuckDB Parquet" {
                    ParquetControls(layer: layer, draft: $draft.parquet)
                }
                if layer.crs == nil, layer.geometry != nil || !draft.x.isEmpty {
                    TextField("Source CRS", text: $draft.crs, prompt: Text("Enter an authority code or WKT"))
                }
                ForEach(layer.warnings.indices, id: \.self) { i in
                    Label(layer.warnings[i], systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
                }
                if !layer.fields.isEmpty { fields }
                if !layer.warnings.isEmpty {
                    Toggle("I reviewed the warnings for \(layer.name)", isOn: $draft.accepted)
                }
            }
        }.padding(.vertical, 10)
    }

    private var fields: some View {
        VStack(alignment: .leading) {
            Text(layer.driver == "GPX" ? "Keep identity and order fields. Other fields are optional." : "Choose columns and output types")
                .font(.headline)
            if layer.driver != "GPX" {
                Text("Use text for IDs. Conversion to a real number uses double precision and can round large integers.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            ForEach(layer.fields.indices, id: \.self) { i in
                let field = layer.fields[i]
                HStack {
                    Text(field.name)
                    Text(field.sourceType).foregroundStyle(.secondary)
                    Spacer()
                    if layer.driver == "GPX" {
                        Toggle("Keep \(field.name)", isOn: Binding(
                            get: { !draft.policies[i].isEmpty },
                            set: { draft.policies[i] = $0 ? (field.suggested ?? "") : "" }
                        )).disabled(["gpx_id", "gpx_order", "gpx_parent", "gpx_segment", "gpx_point"].contains(field.name))
                    } else {
                        Picker("Import \(field.name) as", selection: $draft.policies[i]) {
                            Text("Omit").tag("")
                            Text("Text").tag("text")
                            Text("Integer").tag("integer")
                            Text("Real").tag("real")
                            Text("Boolean").tag("boolean")
                        }.labelsHidden().frame(width: 146)
                            .disabled(field.suggested == nil || field.name.lowercased() == "geom" || (mapping != nil && ["kml_key", "kml_id"].contains(field.name)))
                    }
                }
            }
        }
    }

    private var coordinates: some View {
        HStack {
            Picker("X", selection: $draft.x) { coordinateChoices }
            Picker("Y", selection: $draft.y) { coordinateChoices }
        }
    }

    @ViewBuilder private var coordinateChoices: some View {
        Text("No coordinate").tag("")
        ForEach(layer.fields.indices, id: \.self) { i in
            Text(layer.fields[i].name).tag(layer.fields[i].name)
        }
    }
}

private struct LocalIntakeView: View {
    @Bindable var model: LocalIntakeModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Import Local Data").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(model.path.lastPathComponent).font(.headline)
            if model.isParquet, model.destination != nil, model.report != nil {
                HStack {
                    if model.revisionPreview == nil {
                        Button("Review Revision of Selected Layer…") { model.reviewParquet() }
                    } else {
                        Button("Back to Import") { model.revisionPreview = nil }
                    }
                }.disabled(model.request.isLoading)
            }
            if model.isTable {
                TableReadControls(model: model).disabled(model.request.isLoading || model.joinResult != nil)
            }
            if let report = model.report {
                Text("\(report.layers.count) available · \(report.bytes) bytes").foregroundStyle(.secondary)
                ScrollView {
                    if let revised = model.revisionPreview {
                        ParquetSummary(review: revised)
                    } else {
                    LazyVStack(alignment: .leading) {
                        if report.kml != nil { KMLRefreshPicker(model: model, report: report) }
                        if let preview = report.sheet {
                            TableSamples(preview: preview)
                        }
                        ForEach(model.drafts) { draft in
                            Divider()
                            IntakeLayerView(layer: draft.layer, draft: draft,
                                            mapping: report.kml?.dropFirst(draft.layer.index).first)
                        }
                    }.disabled(model.request.isLoading || model.table != model.inspectedForm || model.joinResult != nil)
                        .padding(.horizontal, 4)
                    }
                }
            } else {
                Spacer()
            }
            if model.isTable, model.destination != nil {
                JoinControls(model: model).disabled(model.request.isLoading)
            }
            if let message = model.message {
                Text(message).textSelection(.enabled).foregroundStyle(.red)
            }
            HStack {
                if model.request.isLoading {
                    ProgressView(model.joinResult != nil ? "Preparing join…" : model.report == nil ? "Inspecting…" : "Preparing layers…")
                        .controlSize(.small)
                } else if model.joinResult == nil {
                    Button("Inspect Again") { model.inspect() }
                }
                Spacer()
                Button("Cancel") {
                    model.request.cancel()
                    model.host?.dismiss(nil)
                }.keyboardShortcut(.cancelAction)
                if model.revisionPreview != nil {
                    Button("Add Revision") { model.add() }.disabled(model.request.isLoading)
                } else if let result = model.joinResult {
                    Button("Apply Join") { model.applyJoin() }
                        .disabled(!result.review.diagnostics.allowed || model.request.isLoading)
                } else {
                    Button(model.prior == nil ? "Import" : "Refresh KML") { model.add() }.keyboardShortcut(.defaultAction)
                        .disabled(model.request.isLoading || model.table != model.inspectedForm || !model.drafts.contains(where: \.include))
                }
            }
        }.padding(20).frame(width: 640, height: model.isTable ? 650 : 590)
            .onAppear { model.inspect() }
            .onDisappear { model.request.cancel() }
    }
}

extension MapDocument {
    static func localDataPanel() -> NSOpenPanel {
        let panel = NSOpenPanel()
        panel.title = "Inspect and Import Local Data"
        panel.message = "Choose a .gdb folder, .gdb.zip, GeoPackage, GeoJSON, shapefile, shapefile ZIP, CSV, TSV, XLSX, GPX, KML, KMZ, Parquet or GeoTIFF."
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        return panel
    }

    @IBAction func inspectLocalData(_ sender: Any?) {
        let panel = Self.localDataPanel()
        guard panel.runModal() == .OK, let file = panel.url else { return }
        inspectLocalFile(file)
    }

    func inspectLocalFile(_ file: URL, catalogAccess: CatalogFolderAccess? = nil) {
        presentLocalIntake(LocalIntakeModel(document: self, path: file, catalogAccess: catalogAccess))
    }

    func presentLocalIntake(_ model: LocalIntakeModel) {
        guard model.document === self, let presenter = windowForSheet?.contentViewController else { return }
        let sheet = NSHostingController(rootView: LocalIntakeView(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
