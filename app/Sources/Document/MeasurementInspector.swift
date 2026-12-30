// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct MapMeasurementPolicy: Codable, Equatable {
    var method: String
    var processingCrs: String?
    var toleranceM: Double
    var maxAccuracyM: Double?
    var verticalUnit: String
    var verticalDatum: String?
}

struct MeasurementPolicyDraft: Equatable {
    var method = "ellipsoidal"
    var processingCrs = ""
    var tolerance = ""
    var accuracy = ""
    var verticalUnit = "unknown"
    var verticalDatum = ""

    init() {}
    init(_ p: MapMeasurementPolicy) {
        method = p.method
        processingCrs = p.processingCrs ?? ""
        tolerance = String(p.toleranceM)
        accuracy = p.maxAccuracyM.map { String($0) } ?? ""
        verticalUnit = p.verticalUnit
        verticalDatum = p.verticalDatum ?? ""
    }
    func policy() throws -> MapMeasurementPolicy {
        guard let tolerance = Double(tolerance), tolerance.isFinite, tolerance > 0 else {
            throw measurementError("Enter a positive ground tolerance in metres.")
        }
        let accuracyText = optionalText(accuracy)
        let metres = accuracyText.flatMap(Double.init)
        if accuracyText != nil && !(metres.map { $0.isFinite && $0 >= 0 } ?? false) {
            throw measurementError("Enter a nonnegative maximum accuracy in metres, or leave it blank.")
        }
        return MapMeasurementPolicy(method: method, processingCrs: optionalText(processingCrs),
                                    toleranceM: tolerance, maxAccuracyM: metres,
                                    verticalUnit: verticalUnit, verticalDatum: optionalText(verticalDatum))
    }
}

private func optionalText(_ value: String) -> String? {
    let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
    return text.isEmpty ? nil : text
}
private func measurementError(_ message: String) -> EngineError { .Failed(message: message) }

struct MeasurementExtent: Codable, Equatable {
    let minX, minY, maxX, maxY: Double
    var bounds: String { "\(minX), \(minY) to \(maxX), \(maxY)" }
}

struct MeasurementOperationInfo: Decodable {
    let sourceCrs, targetCrs, pipeline, projVersion, projDbSha256: String
    let accuracyM: Double?
    let areaOfInterestWgs84: MeasurementExtent
    let areaOfUseWgs84: MeasurementExtent?
    struct Grid: Decodable { let name, sha256: String }
    let grids: [Grid]
}

struct ProcessingCrsInfo: Decodable {
    let targetCrs: String
    let suggested: Bool
    let extentWgs84, areaOfUseWgs84: MeasurementExtent
    let metresPerUnit, maxSampledScaleError, scaleErrorLimit: Double
    let operation: MeasurementOperationInfo
}

struct MapMeasurement: Decodable {
    struct Dimensions: Decodable {
        let hasZ, hasM: Bool
        let measuredAxes: String
        let verticalMetresPerUnit, sourceVerticalMetresPerUnit: Double?
        let sourceVerticalUnit, sourceVerticalDatum: String?
    }
    struct Recipe: Decodable { let documentId: String; let documentRevision: UInt64 }
    let sourceCrs, axisOrder, sourceHorizontalUnit: String
    let lengthM, areaM2: Double
    let ellipsoid: String?
    let metresPerSourceUnit, radiansPerSourceUnit: Double?
    let dimensions: Dimensions
    let operation: MeasurementOperationInfo
    let planar: ProcessingCrsInfo?
    let policy: MapMeasurementPolicy
    let recipe: Recipe
}

@MainActor @Observable
final class MeasurementInspectorModel {
    let document: MapDocument
    @ObservationIgnored weak var host: NSViewController?
    let owner: DocumentLifecycleControl
    var tab = "Measure"
    var input: String { didSet { clearMeasurement() } }
    static let exampleWKT = "LINESTRING (-113.2 46.8, -113.0 47.0)"
    var wkt = MeasurementInspectorModel.exampleWKT { didSet { clearMeasurement() } }
    var sourceCrs = "EPSG:4326" { didSet { clearMeasurement() } }
    var draft = MeasurementPolicyDraft() { didSet { clearMeasurement() } }
    enum ExtentOrigin: Equatable {
        case example, measured(String), edited

        var label: String {
            switch self {
            case .example: "Example bounds · Montana. Use the measured extent or enter your own coordinates."
            case .measured(let name): "Bounds copied from \(name)"
            case .edited: "Edited bounds · Verify all four coordinates before checking the CRS."
            }
        }
    }
    private(set) var extentOrigin: ExtentOrigin = .example
    var extentCrs = "EPSG:4326" { didSet { clearProcessing() } }
    var west = "-113.2" { didSet { if oldValue != west { extentOrigin = .edited; clearProcessing() } } }
    var south = "46.8" { didSet { if oldValue != south { extentOrigin = .edited; clearProcessing() } } }
    var east = "-113.0" { didSet { if oldValue != east { extentOrigin = .edited; clearProcessing() } } }
    var north = "47.0" { didSet { if oldValue != north { extentOrigin = .edited; clearProcessing() } } }
    var candidate = "" { didSet { clearProcessing() } }

    private(set) var revision: UInt64?
    private(set) var stored = false
    struct Feature: Equatable {
        let layer: String
        let id: Int64
    }
    var feature: Feature? {
        let state = document.state
        guard let layer = state.selectedFeatureLayerID,
              state.selectedLayerIDs.isEmpty || state.selectedLayerID == layer,
              state.layers.contains(where: { $0.id == layer }),
              state.selectedFeatureIDs.count == 1, let id = state.selectedFeatureIDs.first else { return nil }
        return Feature(layer: layer, id: id)
    }
    var blocked: String? {
        if revision == nil || owner.isClosed() { return "Reopen the inspector on the current map." }
        if input == "feature" && feature == nil { return "Select one feature in the attribute table, then reopen the inspector." }
        if input == "wkt" && (optionalText(wkt) == nil || optionalText(sourceCrs) == nil) { return "Enter a geometry and its source CRS." }
        if draft.method == "planar" && optionalText(draft.processingCrs) == nil { return "Choose a processing CRS for planar measurement." }
        return nil
    }
    private var measuredFeature: Feature?
    private(set) var measured: MapMeasurement?
    private(set) var record: String?
    private(set) var processing: ProcessingCrsInfo?
    var message: String?
    let measurementRequest = MetadataRequest()
    let processingRequest = MetadataRequest()

    init(document: MapDocument) {
        self.document = document
        owner = document.engine.documentLifecycleControl()
        input = document.state.selectedFeatureIDs.count == 1 && document.state.selectedFeatureLayerID != nil ? "feature" : "wkt"
        reload()
    }

    private func checkOwner() throws {
        guard !owner.isClosed(), owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() else {
            throw measurementError("The map was closed or replaced. Reopen its measurement inspector.")
        }
    }
    func reload() {
        struct Inspection: Decodable { let revision: UInt64; let stored: Bool; let policy: MapMeasurementPolicy }
        do {
            try checkOwner()
            let value = try CatalogJSON.decode(Inspection.self, from: document.engine.measurementPolicy())
            try checkOwner()
            revision = value.revision
            stored = value.stored
            draft = MeasurementPolicyDraft(value.policy)
            message = nil
        } catch { message = tableErrorMessage(error) }
    }
    func clearMeasurement() { measurementRequest.cancel(); measured = nil; record = nil; measuredFeature = nil }
    private func clearProcessing() { processingRequest.cancel(); processing = nil }
    func dismiss() { clearMeasurement(); clearProcessing() }

    @discardableResult
    func measure() -> Task<Void, Never>? {
        struct Source: Encodable {
            let type: String
            var layerId: String?
            var featureId: Int64?
            var wkt: String?
            var sourceCrs: String?
        }
        struct Request: Encodable { let source: Source; let policy: MapMeasurementPolicy }
        clearMeasurement()
        do {
            try checkOwner()
            if let blocked { throw measurementError(blocked) }
            let subject = input == "feature" ? feature : nil
            let requestedRevision = document.engine.revision()
            let source: Source
            if input == "feature" {
                guard let subject else { throw measurementError("Select one feature.") }
                source = Source(type: "feature", layerId: subject.layer, featureId: subject.id)
            } else {
                source = Source(type: "wkt", wkt: wkt, sourceCrs: sourceCrs)
            }
            let payload = try CatalogJSON.encodeText(Request(source: source, policy: try draft.policy()))
            let engine = document.engine
            message = nil
            return measurementRequest.start(prepare: { try engine.inspectMeasurement(requestJson: payload) }, apply: { [self] json in
                try checkOwner()
                let result = try CatalogJSON.decode(MapMeasurement.self, from: json)
                guard result.recipe.documentRevision == document.engine.revision(),
                      result.recipe.documentRevision == requestedRevision,
                      subject == nil || subject == feature else {
                    throw measurementError("The geometry or map changed. Measure the current geometry again.")
                }
                measuredFeature = subject
                measured = result
                record = json
            }, failure: { [self] in message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }

    func useMeasuredExtent() {
        guard let measured else { return }
        let origin: String
        if let feature = measuredFeature {
            let name = document.state.layers.first { $0.id == feature.layer }?.name ?? feature.layer
            origin = "\(name) · Feature \(feature.id)"
        } else {
            origin = wkt == Self.exampleWKT ? "Example WKT" : "Custom WKT"
        }
        extentCrs = measured.sourceCrs
        let area = measured.operation.areaOfInterestWgs84
        west = String(area.minX); south = String(area.minY)
        east = String(area.maxX); north = String(area.maxY)
        extentOrigin = .measured(origin)
    }
    @discardableResult
    func checkCrs() -> Task<Void, Never>? {
        clearProcessing()
        do {
            try checkOwner()
            guard let w = Double(west), let s = Double(south), let e = Double(east), let n = Double(north),
                  [w, s, e, n].allSatisfy(\.isFinite) else { throw measurementError("Enter four finite WGS84 extent coordinates in degrees.") }
            let extent = try CatalogJSON.encodeText(MeasurementExtent(minX: w, minY: s, maxX: e, maxY: n))
            let engine = document.engine, source = extentCrs, target = optionalText(candidate)
            message = nil
            return processingRequest.start(prepare: {
                try engine.inspectProcessingCrs(sourceCrs: source, extentJson: extent, targetCrs: target)
            }, apply: { [self] json in
                try checkOwner()
                processing = try CatalogJSON.decode(ProcessingCrsInfo.self, from: json)
            }, failure: { [self] in message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    func acceptCrs() {
        guard let processing else { return }
        draft.method = "planar"
        draft.processingCrs = processing.targetCrs
        message = nil
        tab = "Policy"
    }
    @discardableResult
    func apply() -> Bool {
        do {
            try checkOwner()
            guard !document.isLocked, let revision else { throw measurementError("Unlock the document and reload its policy before applying changes.") }
            let policy = try draft.policy()
            if let target = policy.processingCrs, target != processing?.targetCrs {
                throw measurementError("Check this processing CRS for your WGS84 extent, then accept it before applying the policy.")
            }
            let admission = try document.beginNativeEngineEdit(in: owner)
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let changed = try document.engine.setMeasurementPolicy(admission: admission, expectedRevision: revision,
                                                                   policyJson: CatalogJSON.encodeText(policy))
            if changed {
                document.registerEngineUndo(actionName: "Set Measurement Policy")
                document.changed()
            }
            reload()
            if message == nil { message = changed ? "Saved the measurement policy to this map." : "The saved policy already matches." }
            return changed
        } catch { message = tableErrorMessage(error); return false }
    }

    func saveRecord(to url: URL) throws {
        try checkOwner()
        guard let record, let measured, measured.recipe.documentRevision == document.engine.revision(),
              measuredFeature == nil || measuredFeature == feature else {
            throw measurementError("Measure the current geometry before saving its record.")
        }
        try Data(record.utf8).write(to: url, options: .atomic)
    }
}

struct MeasurementInspector: View {
    @Bindable var model: MeasurementInspectorModel
    @State private var locked = false
    private var featureTitle: String {
        let state = model.document.state
        guard let feature = model.feature, let layer = state.layers.first(where: { $0.id == feature.layer }) else {
            return "No single feature selected"
        }
        return "\(layer.name) · Feature \(feature.id)"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Measurement Inspector").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                Label(model.input == "feature" ? featureTitle : "WKT geometry", systemImage: "ruler")
                    .lineLimit(1).truncationMode(.middle)
            }
            HStack {
                Text("Display CRS").foregroundStyle(.secondary)
                Text(model.document.state.crs).lineLimit(1).truncationMode(.middle).help(model.document.state.crs)
                Spacer()
                Text(model.draft.method.capitalized).fontWeight(.medium)
            }
            Picker("Inspector section", selection: $model.tab) {
                ForEach(["Measure", "Processing CRS", "Policy"], id: \.self) { Text($0).tag($0) }
            }.pickerStyle(.segmented)
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    switch model.tab {
                    case "Policy": policyForm
                    case "Processing CRS": processingForm
                    default: measurementForm
                    }
                }.padding(4).frame(maxWidth: .infinity, alignment: .leading)
            }
            if let message = model.message {
                ScrollView {
                    Text(message).font(.callout).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }.frame(height: 42)
            }
            Divider()
            HStack {
                Spacer()
                Button("Done") { model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(18).frame(width: 620, height: min(582, max(404, (model.document.windowForSheet?.contentLayoutRect.height ?? 565) - 18)))
        .onDisappear { model.dismiss() }
        .onReceive(model.document.publisher(for: \.isLocked, options: [.initial, .new])) { locked = $0 }
        .onChange(of: model.feature) { if model.input == "feature" { model.clearMeasurement() } }
        .onChange(of: model.document.state.revision) { model.clearMeasurement() }
    }

    private func readout(_ name: String, _ value: String) -> some View {
        Text("\(name) · \(value)").textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
    }
    private func field(_ name: String, _ value: Binding<String>, prompt: String = "") -> some View {
        LabeledContent(name) { TextField(name, text: value, prompt: Text(prompt)).labelsHidden().accessibilityLabel(name) }
    }
    private var measurementForm: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Geometry", selection: $model.input) {
                Text("Selected feature").tag("feature")
                Text("Example or custom WKT").tag("wkt")
            }.pickerStyle(.segmented).labelsHidden()
            if model.input == "wkt" {
                Text("The initial example is independent of the map selection. Replace it with your own coordinates.")
                    .font(.callout).foregroundStyle(.secondary)
                field("Geometry CRS", $model.sourceCrs)
                TextEditor(text: $model.wkt).font(.system(.body, design: .monospaced))
                    .frame(height: 55).border(.secondary.opacity(0.4)).accessibilityLabel("Control geometry in WKT")
            }
            HStack {
                Button("Measure") { model.measure() }
                    .disabled(model.measurementRequest.isLoading || model.blocked != nil)
                    .keyboardShortcut(.return, modifiers: .command)
                if model.measurementRequest.isLoading { ProgressView("Measuring geometry…").controlSize(.small) }
                else if let reason = model.blocked { Text(reason).foregroundStyle(.secondary) }
                else { Text("Uses the current policy draft. Source coordinates stay unchanged.").font(.callout).foregroundStyle(.secondary) }
            }
            if let r = model.measured {
                Divider()
                HStack(spacing: 24) {
                    quantity("Horizontal length", value: r.lengthM, unit: "m")
                    quantity("Area", value: r.areaM2, unit: "m²")
                }
                readout("Source CRS", r.sourceCrs)
                readout("Method used", r.policy.method.capitalized)
                readout("Source horizontal unit", r.sourceHorizontalUnit)
                readout("Measured axes", r.dimensions.measuredAxes)
                readout("Ellipsoid", r.ellipsoid ?? "Planar coordinates")
                readout("Axis order", r.axisOrder)
                operation(r.operation)
                DisclosureGroup("Dimensions, tolerances and source details") {
                    VStack(alignment: .leading, spacing: 6) {
                        if let factor = r.metresPerSourceUnit { readout("Metres per source unit", String(factor)) }
                        if let factor = r.radiansPerSourceUnit { readout("Radians per source unit", String(factor)) }
                        readout("Geometry dimensions", "Z \(r.dimensions.hasZ ? "present" : "absent") · M \(r.dimensions.hasM ? "present" : "absent")")
                        readout("Document measured", r.recipe.documentId)
                        readout("Document revision measured", String(r.recipe.documentRevision))
                        readout("Ground tolerance", "\(r.policy.toleranceM) m")
                        readout("Maximum operation error", r.policy.maxAccuracyM.map { "\($0) m" } ?? "Unspecified")
                        readout("Declared vertical unit", verticalName(r.policy.verticalUnit))
                        readout("Declared vertical datum", r.policy.verticalDatum ?? "Unknown")
                        readout("Source vertical unit", r.dimensions.sourceVerticalUnit ?? "Unknown")
                        readout("Source vertical datum", r.dimensions.sourceVerticalDatum ?? "Unknown")
                        if let factor = r.dimensions.sourceVerticalMetresPerUnit { readout("Metres per source vertical unit", String(factor)) }
                        if let factor = r.dimensions.verticalMetresPerUnit { readout("Metres per vertical unit", String(factor)) }
                    }
                }
                if let planar = r.planar { processingResult(planar) }
                Button("Save Measurement Record…") {
                    let panel = NSSavePanel()
                    panel.allowedContentTypes = [.json]
                    panel.nameFieldStringValue = "Measurement.json"
                    if panel.runModal() == .OK, let url = panel.url {
                        do { try model.saveRecord(to: url) } catch { model.message = tableErrorMessage(error) }
                    }
                }
            }
        }
    }

    private func quantity(_ label: String, value: Double, unit: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(.callout).foregroundStyle(.secondary)
            Text("\(value.formatted(.number.precision(.significantDigits(1...12)))) \(unit)")
                .font(.title3.weight(.medium)).monospacedDigit().textSelection(.enabled)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func verticalName(_ unit: String) -> String {
        switch unit {
        case "metres": "Metres"
        case "international_feet": "International feet"
        case "us_survey_feet": "US survey feet"
        default: "Unknown"
        }
    }
    private var policyForm: some View {
        VStack(alignment: .leading, spacing: 10) {
            if locked { Label("Unlock this document to apply a policy.", systemImage: "lock") }
            if let revision = model.revision { readout(model.stored ? "Stored in map" : "Project default", "Revision \(revision)") }
            Picker("Horizontal method", selection: $model.draft.method) {
                Text("Ellipsoidal").tag("ellipsoidal")
                Text("Planar").tag("planar")
            }
            field("Processing CRS", $model.draft.processingCrs, prompt: "Optional for ellipsoidal measurements")
            Button("Review Processing CRS…") {
                model.candidate = model.draft.processingCrs
                model.tab = "Processing CRS"
            }
            if let checked = model.processing, checked.targetCrs == model.draft.processingCrs {
                Text(model.extentOrigin.label).font(.callout).foregroundStyle(.secondary)
            } else {
                Text("Check a suggested or explicit processing CRS for your area of interest.").font(.caption)
            }
            field("Ground tolerance (m)", $model.draft.tolerance)
            field("Maximum operation error (m)", $model.draft.accuracy, prompt: "Optional")
            Picker("Vertical unit", selection: $model.draft.verticalUnit) {
                ForEach(["unknown", "metres", "international_feet", "us_survey_feet"], id: \.self) {
                    Text(verticalName($0)).tag($0)
                }
            }
            field("Vertical datum", $model.draft.verticalDatum, prompt: "Unknown")
            HStack {
                Button("Apply Policy") { model.apply() }.disabled(locked || model.revision == nil)
                Button("Reload Saved Policy") { model.reload() }
            }
        }
    }
    private var processingForm: some View {
        VStack(alignment: .leading, spacing: 10) {
            field("Source CRS", $model.extentCrs)
            Text("Area of interest in WGS84 degrees").font(.headline)
            Grid(alignment: .leading) {
                GridRow { field("West", $model.west); field("East", $model.east) }
                GridRow { field("South", $model.south); field("North", $model.north) }
            }
            Button("Use Measured Extent") { model.useMeasuredExtent() }.disabled(model.measured == nil)
            Text(model.extentOrigin.label).font(.callout).foregroundStyle(.secondary)
            field("Candidate processing CRS", $model.candidate, prompt: "Leave blank for a local suggestion")
            Button("Check Processing CRS") { model.checkCrs() }.disabled(model.processingRequest.isLoading)
            if model.processingRequest.isLoading { ProgressView("Checking coordinate operation…").controlSize(.small) }
            if let crs = model.processing {
                processingResult(crs)
                operation(crs.operation)
                Button("Use for Planar Measurement") { model.acceptCrs() }
            }
        }
    }
    private func processingResult(_ crs: ProcessingCrsInfo) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            readout(crs.suggested ? "Suggested processing CRS" : "Checked processing CRS", crs.targetCrs)
            readout("Metres per processing unit", String(crs.metresPerUnit))
            readout("CRS area of use (WGS84)", crs.areaOfUseWgs84.bounds)
            readout("Maximum sampled scale error", crs.maxSampledScaleError.formatted(.percent.precision(.significantDigits(1...5))))
            readout("Scale error limit", crs.scaleErrorLimit.formatted(.percent))
        }
    }
    private func operation(_ op: MeasurementOperationInfo) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            readout("Required grids", op.grids.isEmpty ? "None" : op.grids.map(\.name).joined(separator: ", "))
            DisclosureGroup("Coordinate operation and resources") {
                VStack(alignment: .leading, spacing: 5) {
                    readout("Coordinate operation", "\(op.sourceCrs) → \(op.targetCrs)")
                    readout("Area of interest (WGS84)", op.areaOfInterestWgs84.bounds)
                    readout("Operation area of use (WGS84)", op.areaOfUseWgs84?.bounds ?? "Unknown")
                    readout("Published operation accuracy", op.accuracyM.map { "\($0) m" } ?? "Unknown")
                    readout("PROJ version", op.projVersion)
                    readout("PROJ database SHA-256", op.projDbSha256)
                    readout("Grid checksums", op.grids.isEmpty ? "None" : op.grids.map { "\($0.name) · \($0.sha256)" }.joined(separator: "\n"))
                    readout("Pipeline", op.pipeline)
                }
            }
        }
    }
}

extension MapDocument {
    @IBAction func showMeasurementInspector(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let model = MeasurementInspectorModel(document: self)
        let content = MeasurementInspector(model: model)
        let sheet = NSHostingController(rootView: content)
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
