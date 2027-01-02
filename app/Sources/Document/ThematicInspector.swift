// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

struct ThematicRecipe: Codable, Equatable {
    var valueSql = ""
    var method = "quantile"
    var classes = 5
    var breaks: [Double] = []
    var denominatorSql: String?
    var perSquareKm = false
    var units = ""
    var low = "#e4f3ef"
    var high = "#09577f"
    var reverse = false
    var nullColor = "#dddddd"
    var invalidColor = "#b14e3c"
    var size: MagnitudeRecipe?
    var palette: ThematicPalette?
    var fixedDomain: ThematicDomain?
}

struct ThematicDraft: Equatable {
    var recipe = ThematicRecipe()
    var denominator = ""
    var cuts = ""
    var magnitude = MagnitudeDraft()

    init(_ recipe: ThematicRecipe = .init()) {
        self.recipe = recipe
        magnitude = MagnitudeDraft(recipe.size)
        denominator = recipe.denominatorSql ?? ""
        cuts = recipe.breaks.map { String($0) }.joined(separator: ", ")
    }

    func payload() throws -> String {
        var value = recipe
        let divisor = denominator.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.method == "categorical" { value.perSquareKm = false }
        value.denominatorSql = value.perSquareKm || value.method == "categorical" || divisor.isEmpty ? nil : divisor
        value.breaks = []
        if value.method == "manual", !cuts.isEmpty {
            value.breaks = try cuts.split(separator: ",", omittingEmptySubsequences: false).map { field in
                guard let number = Double(field.trimmingCharacters(in: .whitespacesAndNewlines)), number.isFinite else {
                    throw EngineError.Failed(message: "Enter finite lower bounds separated by commas.")
                }
                return number
            }
        }
        value.size = try magnitude.payload()
        return try CatalogJSON.encodeText(value)
    }
}

struct ThematicReport: Decodable {
    struct Summary: Decodable {
        let rows, nulls, zeroDenominators, invalid, negative, nonFinite, excluded: Int
        let minimum, maximum: Double?
        let counts, histogram: [Int]

        var domain: String {
            guard let minimum, let maximum else { return "Categorical" }
            return "\(minimum) to \(maximum)"
        }
    }
    struct Entry: Decodable, Identifiable {
        let id, label, color: String
    }
    let summary: Summary
    let classes: [Entry]
    let previous: Summary?
    let sizes: MagnitudeReport?
    let membershipChanges: Int?
    let zeroValues: Int?
    let affectedLegends: [String]
    let members: [[Int64]]?
    // Only the native studio includes page legend details. Portable
    // previews still supply class colors and counts for the chat key.
    private let studioLegends: [Legend]?
    var legends: [Legend] { studioLegends ?? [] }
    private enum CodingKeys: String, CodingKey {
        case summary, classes, previous, sizes, membershipChanges, zeroValues, affectedLegends, members
        case studioLegends = "legends"
    }
    struct Legend: Decodable, Identifiable {
        struct Row: Decodable {
            let rule: Int
            let label, source: String
            let hidden: Bool
        }
        let id, name, page: String
        let entries: [Row]
        let orphans: Int
        let error: String?
    }
    var reconciles: Bool {
        studioLegends != nil && classes.count == summary.counts.count && (members == nil || members?.map(\.count) == summary.counts) &&
        summary.counts.reduce(0, +) + summary.excluded == summary.rows &&
        summary.nulls + summary.invalid + summary.nonFinite + summary.zeroDenominators == summary.excluded
    }
}

@MainActor @Observable
final class ThematicInspectorModel {
    let document: MapDocument
    let layerID: String
    let owner: DocumentLifecycleControl
    let guide: ThematicGuide?
    var measure: ThematicGoal.Measure {
        didSet { if oldValue != measure { cancel() } }
    }
    private(set) var verifiedBinding = false
    private var savedRecipe: ThematicRecipe?
    private(set) var sizeReview: String?
    let request = MetadataRequest()
    let catalogRequest = MetadataRequest()
    private(set) var catalog: ThematicCatalog?
    @ObservationIgnored weak var host: NSViewController?
    private var operation: ThematicOperation?
    private(set) var revision: UInt64?
    private(set) var saved: ThematicReport.Summary?
    private(set) var report: ThematicReport?
    var highlighted: String?
    var legendID: String?
    var current: Bool {
        guard let revision else { return false }
        return revision == document.state.revision && !owner.isClosed() &&
            owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() &&
            document.state.selectedLayerID == layerID
    }
    var mayApply: Bool {
        current && !document.state.isLocked(layerID) && report?.reconciles == true
    }
    private(set) var savedSizes: MagnitudeReport?
    var probe = "0, 1, 4, null" { didSet { measured = [] } }
    private(set) var measured: [MagnitudeEntry] = []
    var draft = ThematicDraft() {
        didSet {
            // SwiftUI can write back the same value when updating a control.
            // Only a changed draft invalidates the operation and its review.
            guard oldValue != draft else { return }
            let needsPreview = request.isLoading || report != nil
            cancel()
            if needsPreview {
                message = "Classification settings changed. Preview again before applying."
            }
        }
    }
    var message: String?

    init(document: MapDocument, guide: ThematicGuide? = nil) {
        self.guide = guide
        measure = guide?.goal.measure ?? .undecided
        self.document = document
        layerID = document.state.selectedLayerID ?? ""
        owner = document.engine.documentLifecycleControl()
        reload()
    }

    private func checkOwner() throws {
        guard !owner.isClosed(), owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() else {
            throw EngineError.Failed(message: "The document was replaced. Reopen Thematic Classification.")
        }
    }

    func checkRevision() throws {
        try checkOwner()
        guard revision == document.engine.revision() else {
            throw EngineError.Failed(message: "This document changed. Reload the classification before continuing.")
        }
    }

    @discardableResult
    func loadFields() -> Task<Void, Never> {
        let engine = document.engine
        let layer = layerID
        return catalogRequest.start(prepare: {
            try engine.thematicCatalog(layerId: layer)
        }, apply: { [self] text in
            try checkRevision()
            catalog = try CatalogJSON.decode(ThematicCatalog.self, from: text)
        }, failure: { [self] error in
            message = tableErrorMessage(error)
        })
    }

    func reload() {
        struct Inspection: Decodable {
            struct Classification: Decodable {
                let spec: ThematicRecipe
                let summary: ThematicReport.Summary
                let sizes: MagnitudeReport?
            }
            let revision: UInt64
            let binding: Classification?
        }
        cancel()
        verifiedBinding = false
        sizeReview = nil
        catalogRequest.cancel()
        catalog = nil
        revision = nil
        saved = nil
        savedRecipe = nil
        savedSizes = nil
        measured = []
        do {
            try checkOwner()
            guard !layerID.isEmpty else { throw EngineError.Failed(message: "Select one imported vector layer first.") }
            let state = try CatalogJSON.decode(Inspection.self, from: document.engine.thematicInspect(layerId: layerID))
            revision = state.revision
            saved = state.binding?.summary
            savedRecipe = state.binding?.spec
            savedSizes = state.binding?.sizes
            draft = ThematicDraft(state.binding?.spec ?? .init())
            if guide != nil, state.binding != nil {
                // Saved presets include the actual cuts. A live automatic
                // recipe on its own would silently estimate them again.
                draft = ThematicDraft(try SavedThematicPreset.read(savedPresetData()).thematic)
            }
            if guide?.chat.rateReview != nil, state.binding == nil {
                draft.recipe.units = "ratio"
            }
            if guide?.goal.measure == .circles && state.binding == nil {
                draft.magnitude.enabled = true
                draft.magnitude.mapping = "area"
            }
            message = nil
            loadFields()
        } catch { message = tableErrorMessage(error) }
    }

    func inspectSizes() {
        struct Probe: Encodable { let values: [Double?] }
        struct Response: Decodable { let entries: [MagnitudeEntry] }
        measured = []
        do {
            try checkOwner()
            guard revision == document.engine.revision() else {
                throw EngineError.Failed(message: "The mapping changed. Reload the saved classification.")
            }
            let values = try probe.split(separator: ",", omittingEmptySubsequences: false).map { text -> Double? in
                let item = text.trimmingCharacters(in: .whitespacesAndNewlines)
                if item.lowercased() == "null" { return nil }
                return try MagnitudeDraft.number(item)
            }
            let request = try CatalogJSON.encodeText(Probe(values: values))
            let result = try document.engine.thematicSizes(layerId: layerID, probeJson: request)
            measured = try CatalogJSON.decode(Response.self, from: result).entries
            message = nil
        } catch { message = tableErrorMessage(error) }
    }

    private func verifySizes(_ preview: [MagnitudeEntry]?, legends: [String]) -> Bool {
        guard let preview, preview == savedSizes?.entries else { return false }
        let samples = preview.filter { $0.value != nil }
        guard !samples.isEmpty else { return false }
        probe = (samples.compactMap { $0.value.map { String($0) } } + ["0", "-1", "null"]).joined(separator: ", ")
        inspectSizes()
        guard Array(measured.prefix(samples.count)) == samples else { return false }
        sizeReview = circleLegendStatus(samples, legends: legends)
        return revision == document.engine.revision()
    }

    func cancel() {
        request.cancel()
        operation?.cancel()
        operation = nil
        report = nil
        highlighted = nil
    }

    @discardableResult
    func preview() -> Task<Void, Never>? {
        cancel()
        do {
            try checkOwner()
            guard let revision else { return nil }
            try bindForReview()
            let work = try document.engine.thematicCapture(layerId: layerID, expectedRevision: revision, specJson: draft.payload())
            message = nil
            operation = work
            return request.start(cancelPreparation: { work.cancel() }, prepare: {
                try work.prepare()
            }, apply: { [self] text in
                try checkRevision()
                let result = try CatalogJSON.decode(ThematicReport.self, from: text)
                guard result.reconciles else {
                    throw EngineError.Failed(message: "The class totals do not match the source rows. Reload and preview again.")
                }
                report = result
                if !result.legends.contains(where: { $0.id == legendID }) { legendID = nil }
            }, failure: { [self] error in
                operation = nil
                message = tableErrorMessage(error)
            })
        } catch { message = tableErrorMessage(error); return nil }
    }

    @discardableResult
    func commit(detach: Bool = false) -> Bool {
        guard let revision, detach ? saved != nil : report != nil else { return false }
        guard current, !document.state.isLocked(layerID) else {
            message = current ? "Unlock the layer or its group in Layers before editing." : "Layer or document changed. Reopen the classification."
            return false
        }
        if let guide {
            guard !detach, guide.available(document), guide.goal.revision == revision else {
                cancel()
                message = "This classification review expired. Inspect the current layer again."
                return false
            }
        }
        let expected = try? CatalogJSON.decode(ThematicRecipe.self, from: draft.payload())
        let expectedCounts = report?.summary.counts
        let sizeSamples = report?.sizes?.entries
        let linked = report?.affectedLegends ?? []
        let action = detach ? "Detach Classification" : "Apply Thematic Classification"
        let changed = document.performScopedEngineEdit(action, expectedHistory: owner, onError: { [self] in
            message = tableErrorMessage($0)
        }) { engine, admission in
            if detach {
                return try engine.thematicDetach(admission: admission, layerId: layerID, expectedRevision: revision)
            }
            guard let operation else { return false }
            return try engine.thematicApply(admission: admission, operation: operation)
        }
        cancel()
        if changed {
            reload()
            if guide != nil {
                let actual = try? CatalogJSON.decode(ThematicRecipe.self, from: draft.payload())
                var comparable = actual
                comparable?.fixedDomain = expected?.fixedDomain
                verifiedBinding = actual != nil && comparable == expected && saved?.counts == expectedCounts &&
                    (expected?.fixedDomain == nil || actual?.fixedDomain == expected?.fixedDomain)
                if verifiedBinding, measure == .circles {
                    verifiedBinding = verifySizes(sizeSamples, legends: linked)
                }
                if verifiedBinding, let guide, let savedRecipe, let counts = saved?.counts {
                    guide.chat.rateReview?.classified(guide.goal, recipe: savedRecipe, counts: counts, document: document)
                }
                if !verifiedBinding { message = "Classification applied. Reopen and inspect the binding before continuing." }
            }
        }
        return changed
    }
}

struct ThematicInspector: View {
    @Bindable var model: ThematicInspectorModel
    private var layerName: String {
        model.document.state.layers.first(where: { $0.id == model.layerID })?.name ?? "No layer selected"
    }

    @State private var pendingPreset: SavedThematicPreset?
    @State private var presetField = ""
    @State private var presetDivisor = ""
    @State private var presetPolicy = "fixed"
    @State private var panel: Panel
    private enum Panel: String, CaseIterable { case values = "Values", symbols = "Symbols", presets = "Presets" }

    init(model: ThematicInspectorModel) {
        self.model = model
        _panel = State(initialValue: model.guide?.goal.measure == .circles ? Panel.symbols : Panel.values)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Thematic Classification").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Spacer()
                Label(layerName, systemImage: "square.3.layers.3d").lineLimit(1).truncationMode(.middle)
                Text("Whole layer").foregroundStyle(.secondary)
            }
            Divider()
            HStack(alignment: .top, spacing: 15) {
                VStack(spacing: 12) {
                    Picker("Classification settings", selection: $panel) {
                        ForEach(Panel.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }.pickerStyle(.segmented).labelsHidden()
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            switch panel {
                            case .values:
                                if let guide = model.guide, !model.verifiedBinding {
                                    ThematicMeasureReview(model: model, goal: guide.goal)
                                }
                                controls
                                if model.draft.recipe.fixedDomain != nil {
                                    Button("Edit Fixed Domain in Presets") { panel = .presets }
                                }
                            case .symbols:
                                Form { ThematicRampPicker(model: model) }
                                Divider()
                                if (model.guide == nil || model.measure == .circles) && (model.draft.recipe.method != "categorical" || model.draft.magnitude.enabled) {
                                    MagnitudeControls(draft: $model.draft.magnitude)
                                }
                                if model.savedSizes != nil {
                                    Text("Inspect saved sizes").font(.headline)
                                    TextField("Normalized values or null", text: $model.probe)
                                    Button("Check Sizes") { model.inspectSizes() }
                                    MagnitudeEntries(entries: model.measured)
                                }
                            case .presets:
                                ThematicAssistant(model: model, pending: $pendingPreset, field: $presetField,
                                                  denominator: $presetDivisor, policy: $presetPolicy)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding(3)
                    }
                    .id(panel)
                    .disabled(model.revision == nil)
                }.frame(width: 334)
                Divider()
                if let report = model.report, model.current {
                    VStack(alignment: .leading, spacing: 8) {
                        if let zero = report.zeroValues { Text("\(zero) valid zero values").monospacedDigit() }
                        ClassificationReview(model: model, report: report)
                    }
                } else {
                    emptyReview
                }
            }
            Divider()
            if let explanation {
                ScrollView {
                    Label(explanation, systemImage: "exclamationmark.triangle")
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }.frame(height: 40)
            }
            HStack {
                Button("Reload") { model.reload() }
                if model.saved != nil && model.guide == nil { Button("Detach Rules") { model.commit(detach: true) }.disabled(!model.current) }
                Spacer()
                if model.request.isLoading {
                    ProgressView("Classifying…").controlSize(.small)
                    Button("Stop") { model.cancel() }
                } else {
                    Button("Preview") { model.preview() }.disabled(!model.current)
                        .keyboardShortcut("p", modifiers: [.command, .shift])
                }
                Button("Apply") { model.commit() }.disabled(!model.mayApply).keyboardShortcut(.return, modifiers: .command)
                Button("Done") { model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
            }
        }.padding(18).frame(width: 766, height: sheetHeight)
            .onDisappear {
                model.cancel()
                model.catalogRequest.cancel()
            }
            .onChange(of: model.message) { _, message in
                if let message { announce(message) }
            }
            .onChange(of: model.report != nil) { _, ready in
                if ready, let report = model.report {
                    announce("Preview ready. \(report.summary.rows) rows, \(report.summary.excluded) excluded. Review counts and linked legends before applying.")
                }
            }
    }

    private var sheetHeight: CGFloat {
        let available = model.document.windowForSheet?.contentLayoutRect.height ?? 600
        return min(586, max(400, available - 20))
    }

    private func announce(_ text: String) {
        guard let view = model.host?.view else { return }
        NSAccessibility.post(element: view, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }

    private var controls: some View {
        Form {
            ThematicFieldPicker(label: "Value field", fields: model.catalog?.fields ?? [], sql: $model.draft.recipe.valueSql)
            TextField("Value SQL", text: $model.draft.recipe.valueSql, prompt: Text("e.g. \"population\""))
            Picker("Method", selection: $model.draft.recipe.method) {
                Text("Categories").tag("categorical")
                Text("Manual breaks").tag("manual")
                Text("Equal intervals").tag("equal_interval")
                Text("Quantiles").tag("quantile")
                Text("Natural breaks").tag("natural_breaks").help("Fisher–Jenks")
            }.disabled(model.draft.recipe.fixedDomain != nil)
            let categories = model.draft.recipe.method == "categorical"
            Stepper("\(categories ? "Category limit" : "Classes") · \(model.draft.recipe.classes)",
                    value: $model.draft.recipe.classes, in: 1...24).disabled(model.draft.recipe.fixedDomain != nil)
            if model.draft.recipe.method == "manual" {
                TextField("Lower bounds", text: $model.draft.cuts, prompt: Text("Separate with commas"))
                    .help("Enter inclusive lower bounds, one fewer than the number of classes.")
                    .disabled(model.draft.recipe.fixedDomain != nil)
            }
            if !categories {
                Toggle("Per square kilometre", isOn: $model.draft.recipe.perSquareKm)
                    .help("Normalize area using the document measurement policy.")
                if !model.draft.recipe.perSquareKm {
                    ThematicFieldPicker(label: "Denominator", fields: model.catalog?.fields ?? [], sql: $model.draft.denominator)
                    TextField("Divisor SQL", text: $model.draft.denominator, prompt: Text("Optional"))
                }
                TextField("Units", text: $model.draft.recipe.units, prompt: Text("Optional label suffix"))
            }
        }
    }

    private var explanation: String? {
        if model.revision != nil && !model.current { return "The target changed. Reselect the layer and reopen Thematic Classification." }
        if let message = model.message { return message }
        if model.document.state.isLocked(model.layerID) { return "Unlock this layer or its group in Layers to apply changes." }
        return nil
    }

    @ViewBuilder private var emptyReview: some View {
        if let saved = model.saved, model.current {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if model.verifiedBinding {
                        Label("Saved fields, units and class counts verified", systemImage: "checkmark.circle")
                    }
                    if let sizeReview = model.sizeReview { Text(sizeReview).font(.callout) }
                    Label("At last classification", systemImage: "clock").font(.headline)
                    Text(saved.minimum == nil ? "Categorical" : "Source range · \(saved.domain)")
                    Text("\(saved.rows) source rows · \(saved.excluded) excluded")
                    Text("Class counts · " + saved.counts.map(String.init).joined(separator: ", ")).monospacedDigit()
                    if let sizes = model.savedSizes { MagnitudeReadout(report: sizes) }
                    if model.guide == nil {
                        Text("Preview to compare a new classification. Detach Rules to edit generated symbols individually.")
                            .foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
        } else {
            ContentUnavailableView("Review the distribution", systemImage: "chart.bar.xaxis",
                description: Text("Choose a field or expression, then Preview to compare classes with a page legend."))
        }
    }
}

extension MapDocument {
    @IBAction func showThematicInspector(_ sender: Any?) {
        reviewMeasure(nil)
    }

    func reviewMeasure(_ guide: ThematicGuide?) {
        guard let presenter = windowForSheet?.contentViewController, guide?.available(self) != false else { return }
        let model = ThematicInspectorModel(document: self, guide: guide)
        let sheet = NSHostingController(rootView: ThematicInspector(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
