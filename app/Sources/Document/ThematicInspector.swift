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
                report = try CatalogJSON.decode(ThematicReport.self, from: text)
            }, failure: { [self] error in
                operation = nil
                message = tableErrorMessage(error)
            })
        } catch { message = tableErrorMessage(error); return nil }
    }

    @discardableResult
    func commit(detach: Bool = false) -> Bool {
        guard let revision, detach ? saved != nil : report != nil else { return false }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Thematic Classification").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(layerName).font(.headline)
            if let sizeReview = model.sizeReview { Text(sizeReview).font(.callout) }
            if let guide = model.guide {
                if model.verifiedBinding {
                    Label("Saved fields, units and class counts verified", systemImage: "checkmark.circle")
                } else { ThematicMeasureReview(model: model, goal: guide.goal) }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ThematicAssistant(model: model).disabled(model.revision == nil)
                    controls.disabled(model.revision == nil)
                    if (model.guide == nil || model.measure == .circles) && (model.draft.recipe.method != "categorical" || model.draft.magnitude.enabled) {
                        MagnitudeControls(draft: $model.draft.magnitude)
                    }
                    if let report = model.report { review(report) }
                    else if let saved = model.saved {
                        Text("Fixed breaks • \(saved.domain) • \(saved.rows) rows at last classification")
                        if let sizes = model.savedSizes { MagnitudeReadout(report: sizes) }
                        Text("Preview to review the draft. Detach to edit generated rules directly.").foregroundStyle(.secondary)
                    }
                    if model.savedSizes != nil {
                        Divider()
                        Text("Inspect the saved mapping").font(.headline)
                        HStack {
                            TextField("Normalized values or null", text: $model.probe)
                            Button("Check Sizes") { model.inspectSizes() }
                        }
                        MagnitudeEntries(entries: model.measured)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            if let message = model.message { Text(message).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Button("Reload") { model.reload() }
                if model.saved != nil && model.guide == nil { Button("Detach Rules") { model.commit(detach: true) } }
                Spacer()
                if model.request.isLoading {
                    ProgressView("Classifying…").controlSize(.small)
                    Button("Stop") { model.cancel() }
                } else {
                    Button("Preview") { model.preview() }.disabled(model.revision == nil)
                        .keyboardShortcut("p", modifiers: [.command, .shift])
                }
                Button("Apply") { model.commit() }.disabled(model.report == nil).keyboardShortcut(.return, modifiers: .command)
                Button("Done") { model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
            }
        }.padding(20).frame(width: 620, height: 620)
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

    private func announce(_ text: String) {
        guard let view = model.host?.view else { return }
        NSAccessibility.post(element: view, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }

    private var controls: some View {
        Form {
            ThematicFieldPicker(label: "Value field", fields: model.catalog?.fields ?? [], sql: $model.draft.recipe.valueSql)
            TextField("Field or SQL expression", text: $model.draft.recipe.valueSql, prompt: Text("e.g. \"population\""))
            Picker("Method", selection: $model.draft.recipe.method) {
                Text("Categories").tag("categorical")
                Text("Manual breaks").tag("manual")
                Text("Equal intervals").tag("equal_interval")
                Text("Quantiles").tag("quantile")
                Text("Natural breaks (Fisher–Jenks)").tag("natural_breaks")
            }.disabled(model.draft.recipe.fixedDomain != nil)
            let categories = model.draft.recipe.method == "categorical"
            Stepper("\(categories ? "Category limit" : "Classes") · \(model.draft.recipe.classes)",
                    value: $model.draft.recipe.classes, in: 1...24).disabled(model.draft.recipe.fixedDomain != nil)
            if model.draft.recipe.method == "manual" {
                TextField("Inclusive lower bounds", text: $model.draft.cuts, prompt: Text("One fewer than classes, comma-separated"))
                    .disabled(model.draft.recipe.fixedDomain != nil)
            }
            if !categories {
                Toggle("Per square kilometre using the document measurement policy", isOn: $model.draft.recipe.perSquareKm)
                if !model.draft.recipe.perSquareKm {
                    ThematicFieldPicker(label: "Denominator field", fields: model.catalog?.fields ?? [], sql: $model.draft.denominator)
                    TextField("Denominator SQL", text: $model.draft.denominator, prompt: Text("Optional"))
                }
                TextField("Units", text: $model.draft.recipe.units, prompt: Text("Optional label suffix"))
            }
            ThematicRampPicker(model: model)
        }
    }

    private func review(_ review: ThematicReport) -> some View {
        let s = review.summary
        return VStack(alignment: .leading, spacing: 5) {
            Text("Preview • \(s.domain) • \(s.rows) rows").font(.headline)
            Text("\(layerName) • \(s.rows - s.excluded) classified • \(review.classes.count) classes • \(model.draft.recipe.units.isEmpty ? "No units specified" : model.draft.recipe.units)")
            if s.excluded > 0 { Text("Excluded values use the missing or invalid style.").foregroundStyle(.orange) }
            if s.counts.contains(0) { Text("Some classes are empty. Review the domain.").foregroundStyle(.orange) }
            if model.draft.recipe.method != "categorical" && review.classes.count < model.draft.recipe.classes {
                Text("Tied cuts or a constant range reduced the class count.").foregroundStyle(.orange)
            }
            if let previous = review.previous {
                Text("Prior domain • \(previous.domain)")
                if let changed = review.membershipChanges { Text("\(changed) rows change class.") }
                else { Text("Input changed. Class memberships cannot be directly compared.") }
            }
            Text("\(s.excluded) excluded • \(s.nulls) null • \(s.invalid) invalid • \(s.nonFinite) nonfinite • \(s.zeroDenominators) zero divisors • \(s.negative) negative")
            if let zero = review.zeroValues { Text("\(zero) valid zero values") }
            if !s.histogram.isEmpty {
                ThematicHistogram(counts: s.histogram)
            }
            ForEach(review.classes.indices, id: \.self) { index in
                let entry = review.classes[index]
                HStack {
                    Rectangle().fill(thematicColor(entry.color)).frame(width: 22, height: 12).accessibilityHidden(true)
                    Text("\(entry.label) · \(s.counts[index]) features · \(entry.color)")
                }
            }
            if let sizes = review.sizes { MagnitudeReadout(report: sizes) }
            Text("Legends affected • \(review.affectedLegends.isEmpty ? "None" : review.affectedLegends.joined(separator: ", "))")
        }.textSelection(.enabled)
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
