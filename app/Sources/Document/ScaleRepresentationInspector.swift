// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct ScaleRepresentationSettings: Codable, Equatable, Sendable {
    var name = "Overview"
    var keyColumn = ""
    var minScale = 5_000.0
    var targetScale = 10_000.0
    var maxScale = 20_000.0
    var unit = "paper_millimetres"
    var tolerance = 0.3
    var gapMetres = 0.0
    var protectedKeys: [String] = []
    var enabled = true

    // Canonically equivalent keys can protect different source features.
    func matchesReview(_ other: Self) -> Bool {
        self == other && name.utf8.elementsEqual(other.name.utf8) && keyColumn.utf8.elementsEqual(other.keyColumn.utf8) &&
            protectedKeys.elementsEqual(other.protectedKeys) { $0.utf8.elementsEqual($1.utf8) }
    }

    func payload(revision: UInt64) throws -> String {
        struct Request: Encodable {
            let expectedRevision: UInt64
            let settings: ScaleRepresentationSettings
        }
        var value = self
        value.protectedKeys = protectedKeys.filter { !$0.isEmpty }
        return try CatalogJSON.encodeText(Request(expectedRevision: revision, settings: value))
    }
}

/// Propose two disjoint inclusive ranges. The user still selects a
/// source key, reviews protected features and applies each preview.
struct CoverageScalePlan: Sendable {
    let denominator, tolerance: Double
    var groundMetres: Double { tolerance * denominator / 1000 }

    init?(_ text: String) {
        guard let mm = text.firstMatch(of: #/(?:^|\s)(\d+(?:\.\d+)?)\s*mm\b/#),
              let scale = text.firstMatch(of: #/\b1\s*[:∶]\s*(\d{1,3}(?:,\d{3})+|\d+)\b/#),
              let denominator = Double(scale.1.replacingOccurrences(of: ",", with: "")),
              let tolerance = Double(mm.1), tolerance.isFinite, tolerance > 0,
              (3...1_000_000_000).contains(denominator), (tolerance * denominator).isFinite else { return nil }
        self.denominator = denominator
        self.tolerance = tolerance
    }

    func draft(overview: Bool, keeping old: ScaleRepresentationSettings) -> ScaleRepresentationSettings {
        var draft = old
        let split = (denominator / 2).rounded(.up)
        draft.name = overview ? "Overview" : "Detail"
        draft.minScale = overview ? split : 1
        draft.targetScale = overview ? denominator : min(100, split - 1)
        draft.maxScale = overview ? denominator * 2 : split - 1
        draft.tolerance = tolerance
        draft.unit = "paper_millimetres"
        return draft
    }
}

struct ScaleRepresentationCounts: Decodable, Sendable {
    let rows, changed, sourceVertices, resultVertices: Int
}

struct ScaleRepresentationInspection: Decodable, Sendable {
    struct Variant: Decodable, Sendable {
        let settings: ScaleRepresentationSettings
        let counts: ScaleRepresentationCounts
    }
    let crs: String
    let metresPerUnit: Double?
    let generalize: Bool
    let stale: [String]
    let variants: [Variant]
}

struct ScaleRepresentationPreview: Decodable, Sendable {
    let groundMetres: Double
    let counts: ScaleRepresentationCounts
    let warnings: [String]
    let before, after: GeographicSurface
}

@MainActor @Observable
final class ScaleRepresentationModel {
    let plan: CoverageScalePlan?
    var printedWidth = ""
    private let document: MapDocument
    private let history: DocumentLifecycleControl
    private let layerID: String
    private var revision: UInt64 = 0
    private var job: CoverageJob?
    @ObservationIgnored weak var host: NSViewController?
    let request = MetadataRequest()
    private(set) var fields: [String] = []
    private(set) var info: ScaleRepresentationInspection?
    private(set) var review: ScaleRepresentationPreview?
    var settings = ScaleRepresentationSettings() { didSet { if !oldValue.matchesReview(settings) { discard() } } }
    var message: String?
    var locked: Bool { document.isLocked || document.state.isLocked(layerID) }
    var height: CGFloat { min(650, max(300, (document.windowForSheet?.contentLayoutRect.height ?? 720) - 48)) }
    var layerName: String { document.state.layers.first { $0.id == layerID }?.name ?? "Select a polygon layer" }

    init(document: MapDocument, plan: CoverageScalePlan? = nil) {
        self.plan = plan
        self.document = document
        history = document.engine.documentLifecycleControl()
        layerID = document.state.selectedLayerID ?? ""
        if let plan { settings = plan.draft(overview: true, keeping: ScaleRepresentationSettings()) }
    }

    func discard() {
        request.cancel()
        job?.cancel()
        job = nil
        review = nil
    }

    private func check() throws {
        guard !history.isClosed(), document.engine.documentLifecycleControl().incarnationId() == history.incarnationId(),
              revision == document.engine.revision() else {
            throw EngineError.Failed(message: "The document changed. Reload before continuing.")
        }
    }

    @discardableResult
    func load() -> Task<Void, Never>? {
        discard()
        fields = []
        info = nil
        message = nil
        revision = document.engine.revision()
        guard !layerID.isEmpty, document.terrainRequests.register(request) else {
            message = "Select an imported polygon layer."
            return nil
        }
        let id = layerID
        let engine = document.engine
        do {
            let work = try engine.prepareCoverage(layerId: id, requestJson: nil)
            job = work
            return request.start(cancelPreparation: { work.cancel() }, prepare: {
                let schema = try engine.describeLayer(layerId: id)
                return (schema.columns.map(\.name).filter { $0 != schema.geometryColumn }, try work.run())
            }, apply: { [self] value in
                try check()
                let inspection = try CatalogJSON.decode(ScaleRepresentationInspection.self, from: value.1)
                fields = value.0
                info = inspection
                if plan == nil, let existing = inspection.variants.first(where: { $0.settings.name.utf8.elementsEqual(settings.name.utf8) }) {
                    settings = existing.settings
                }
            }, failure: { [self] error in message = tableErrorMessage(error) })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    @discardableResult
    func preview() -> Task<Void, Never>? {
        discard()
        do {
            try check()
            guard document.terrainRequests.register(request) else { return nil }
            let payload = try settings.payload(revision: revision)
            let work = try document.engine.prepareCoverage(layerId: layerID, requestJson: payload)
            job = work
            message = nil
            return request.start(cancelPreparation: { work.cancel() }, prepare: { try work.run() },
                apply: { [self] text in
                    try check()
                    review = try CatalogJSON.decode(ScaleRepresentationPreview.self, from: text)
                }, failure: { [self] error in
                    discard()
                    message = tableErrorMessage(error)
                })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    @discardableResult
    func apply() -> Bool {
        guard review != nil, let job else { return false }
        do { try check() } catch { discard(); message = tableErrorMessage(error); return false }
        let changed = document.performScopedEngineEdit("Set Scale Representation", changesSchema: true,
            expectedHistory: history, onError: { [self] error in message = tableErrorMessage(error) }) { engine, admission in
                _ = try engine.commitCoverageNative(admission: admission, job: job)
                return true
            }
        discard()
        if changed { load() }
        return changed
    }
}

struct ScaleRepresentationInspector: View {
    @Bindable var model: ScaleRepresentationModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Scale representations").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(model.layerName).font(.headline)
            if model.locked {
                Label("Unlock the document and layer to replace a drawing.", systemImage: "lock")
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let review = model.review { comparison(review) }
                    if let info = model.info {
                        Text("\(info.crs) • Polygon coverage • Original coordinates retained for data export")
                        if info.metresPerUnit == nil {
                            Text("Use a projected EPSG layer with known linear units.").foregroundStyle(.orange)
                        }
                        if !info.generalize { Text("Generalization is turned off in the layer style.") }
                        if let plan = model.plan { scaleChoices(plan, info: info) }
                        saved(info)
                        controls
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            if let message = model.message { Text(message).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Button("Reload") { model.load() }
                Spacer()
                if model.request.isLoading {
                    ProgressView().controlSize(.small)
                    Button("Stop") { model.discard() }
                } else {
                    Button("Preview") { model.preview() }.disabled(model.locked || model.info?.metresPerUnit == nil)
                }
                if model.review != nil { Button("Discard") { model.discard() } }
                Button("Apply") { model.apply() }.disabled(model.locked || model.review == nil)
                Button("Done") { model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
            }
        }.padding(20).frame(width: 640, height: model.height)
            .onAppear { model.load() }.onDisappear { model.discard() }
    }

    @ViewBuilder private func scaleChoices(_ plan: CoverageScalePlan, info: ScaleRepresentationInspection) -> some View {
        HStack {
            Text("Assistant suggestions")
            Button("Detail range") { model.settings = plan.draft(overview: false, keeping: model.settings) }
            Button("Overview range") { model.settings = plan.draft(overview: true, keeping: model.settings) }
        }
        TextField("Printed map width in mm", text: $model.printedWidth)
        if let width = Double(model.printedWidth), width.isFinite, width > 0 {
            Text("At target scale the frame spans \((width * model.settings.targetScale / 1000).formatted()) ground metres.")
        }
        if info.variants.contains(where: { $0.settings.name == model.settings.name }) {
            Text("Applying replaces the existing \(model.settings.name) variant.").foregroundStyle(.orange)
        }
        Text("Protect a key on either side to keep its shared boundary fixed. Check the original and proposed shapes at both scales.")
    }

    @ViewBuilder private func saved(_ info: ScaleRepresentationInspection) -> some View {
        if !info.variants.isEmpty {
            Text("Saved drawings").font(.headline)
            Text("Choose a name to review its settings. In Drawing Board, click a polygon with Edit Anchors and choose View at Target Scale in Anchor Options.")
                .font(.callout).foregroundStyle(.secondary)
            ForEach(Array(info.variants.enumerated()), id: \.offset) { _, item in
                HStack {
                    Button(item.settings.name) { model.settings = item.settings }
                    Text("1∶\(item.settings.minScale.formatted()) to 1∶\(item.settings.maxScale.formatted())")
                    Text("\(item.counts.resultVertices) vertices")
                    if info.stale.contains(where: { $0.utf8.elementsEqual(item.settings.name.utf8) }) { Text("Source changed").foregroundStyle(.orange) }
                    if !item.settings.enabled { Text("Disabled") }
                }
            }
        }
    }

    private var controls: some View {
        Form {
            TextField("Name", text: $model.settings.name)
            Picker("Stable feature key", selection: $model.settings.keyColumn) {
                Text("Choose a field").tag("")
                ForEach(model.fields, id: \.self) { Text($0).tag($0) }
            }
            TextField("Minimum denominator", value: $model.settings.minScale, format: .number)
            TextField("Target denominator", value: $model.settings.targetScale, format: .number)
            TextField("Maximum denominator", value: $model.settings.maxScale, format: .number)
            Picker("Tolerance unit", selection: $model.settings.unit) {
                Text("Paper millimetres at target scale").tag("paper_millimetres")
                Text("Projected ground metres").tag("ground_metres")
            }
            TextField("Tolerance", value: $model.settings.tolerance, format: .number)
            TextField("Reject gaps narrower than (metres)", value: $model.settings.gapMetres, format: .number)
            TextField("Protected keys", text: Binding(
                get: { model.settings.protectedKeys.joined(separator: "\n") },
                set: { model.settings.protectedKeys = $0.components(separatedBy: "\n") }
            ), prompt: Text("One key per line"), axis: .vertical)
            Toggle("Display this geometry inside its scale range", isOn: $model.settings.enabled)
        }
    }

    @ViewBuilder private func comparison(_ review: ScaleRepresentationPreview) -> some View {
        Text("Review at 1∶\(model.settings.targetScale.formatted())").font(.headline)
        Text("\(review.counts.changed) of \(review.counts.rows) polygons changed • \(review.groundMetres.formatted()) m tolerance")
        Text("\(review.counts.sourceVertices) source vertices → \(review.counts.resultVertices) result vertices")
        Canvas { context, _ in
            for path in review.before.paths {
                GeographicEditCanvas.draw(path, in: &context, color: .secondary, weight: 1, dashed: false)
            }
            for path in review.after.paths {
                GeographicEditCanvas.draw(path, in: &context, color: .accentColor, weight: 2, dashed: true)
            }
        }
        .frame(width: review.before.widthPt, height: review.before.heightPt)
        .background(.quaternary)
        .accessibilityLabel("Original solid edges and proposed dashed edges")
        Text("Solid • original     Dashed • proposed").font(.caption)
        ForEach(review.warnings, id: \.self) { Text($0) }
    }
}

extension MapDocument {
    @IBAction func showScaleRepresentations(_ sender: Any?) {
        _ = presentScaleRepresentations(plan: nil)
    }

    func presentScaleRepresentations(plan: CoverageScalePlan?) -> ScaleRepresentationModel? {
        guard let presenter = windowForSheet?.contentViewController else { return nil }
        let model = ScaleRepresentationModel(document: self, plan: plan)
        let sheet = NSHostingController(rootView: ScaleRepresentationInspector(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
        return model
    }
}
