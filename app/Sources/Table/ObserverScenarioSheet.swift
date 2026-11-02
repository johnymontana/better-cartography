// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

private struct CohortDay: Codable, Equatable, Sendable {
    var year, month, day: Int
    var text: String { String(format: "%04d-%02d-%02d", year, month, day) }
    init(_ value: String) throws {
        let parts = value.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.map(\.count) == [4,2,2], let year = Int(parts[0]), let month = Int(parts[1]), let day = Int(parts[2])
        else { throw CocoaError(.formatting, userInfo: [NSLocalizedDescriptionKey: "Enter dates as YYYY-MM-DD."]) }
        self.year = year; self.month = month; self.day = day
    }
}
private struct CohortQuestionValue: Codable, Equatable, Sendable {
    var kind: String
    var date, start, end: CohortDay?
}
private struct CohortDefinitionValue: Codable, Equatable, Sendable {
    let source_fork, purpose: String
    let question: CohortQuestionValue
    let unknown: String
    let selected_features: [String]?
}
private struct ScenarioDraft: Equatable {
    var id = "historical", fork = "", purpose = "", kind = "operating_during", unknown = "keep_uncertain"
    var start = "", end = "", explicit = false, ids = ""
    func request(_ revision: UInt64) throws -> String {
        struct Request: Encodable {
            let operation_id, scenario_id: String
            let expected_revision: UInt64
            let definition: CohortDefinitionValue
        }
        var q = CohortQuestionValue(kind: kind)
        if kind == "operating_on" { q.date = try CohortDay(start) }
        if kind == "operating_during" { q.start = try CohortDay(start); q.end = try CohortDay(end) }
        let keys = ids.split(whereSeparator: { $0.isNewline || $0 == "," }).map { $0.trimmingCharacters(in: .whitespaces) }
        let d = CohortDefinitionValue(source_fork: fork, purpose: purpose, question: q, unknown: unknown, selected_features: explicit ? keys : nil)
        return String(decoding: try JSONEncoder().encode(Request(operation_id: UUID().uuidString, scenario_id: id, expected_revision: revision, definition: d)), as: UTF8.self)
    }
}
private struct CohortReceiptView: Decodable, Sendable {
    let included, excluded, uncertain: UInt64
    let source_revision: UInt64
    let definition: CohortDefinitionValue
}
private struct CohortMemberView: Decodable, Identifiable, Sendable {
    struct Decision: Decodable, Sendable { let membership, reason: String; let episode_ids, structure_ids, citation_ids: [String] }
    let local_feature_id, site_id: String
    let changed: Bool
    let decision: Decision
    var id: String { local_feature_id }
}
private struct CohortReview: Decodable, Sendable {
    let revision: UInt64
    let digest: String
    let receipt: CohortReceiptView
    let rows: [CohortMemberView]
    let removed_ids: [String]
}
private struct CohortOptions: Decodable, Sendable {
    struct Fork: Decodable, Identifiable, Sendable { let id, name: String }
    struct Scenario: Decodable, Identifiable, Sendable { let id: String; let cohort: CohortReceiptView? }
    let revision: UInt64
    let saved: Bool
    let forks: [Fork], scenarios: [Scenario]
}
private struct CohortInspection: Decodable, Sendable {
    struct Page: Decodable, Sendable { let rows: [CohortMemberView]; let next: String? }
    let revision: UInt64
    let receipt: CohortReceiptView
    let current: Bool
    let page: Page
}
private func decodeCohort<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
    try JSONDecoder().decode(type, from: Data(json.utf8))
}

@MainActor @Observable
private final class ScenarioEditor {
    let document: MapDocument
    let io = MetadataRequest()
    var draft = ScenarioDraft()
    var options: CohortOptions?
    var note = ""
    var review: CohortReview?
    var inspection: CohortInspection?
    var pageIndex = 0
    var changedOnly = false
    private var owner: DocumentLifecycleControl?
    private var staged: PreparedObserverScenario?
    init(_ document: MapDocument) { self.document = document }
    private func owns(_ history: DocumentLifecycleControl, _ revision: UInt64) -> Bool {
        !history.isClosed() && history.incarnationId() == document.engine.documentLifecycleControl().incarnationId() && document.engine.revision() == revision
    }
    func invalidate() { io.cancel(); try? staged?.discard(); staged = nil; review = nil; inspection = nil; pageIndex = 0 }
    func load(_ preferred: String? = nil) {
        invalidate()
        options = nil; owner = nil
        let engine = document.engine, history = engine.documentLifecycleControl()
        do {
            let options = try decodeCohort(CohortOptions.self, engine.observerScenarioOptions())
            guard owns(history, options.revision) else { note = "Reload the scenarios for the current document."; return }
            self.options = options; owner = history; choose(preferred ?? options.scenarios.first?.id ?? "historical")
            if !options.saved { note = "Save the visibility analysis settings before preparing a scenario." }
            else if options.forks.isEmpty { note = "Create an editable geographic point layer and add its source evidence first." }
        } catch { note = tableErrorMessage(error) }
    }
    func choose(_ id: String) {
        invalidate(); note = ""; draft = ScenarioDraft(); draft.id = id
        guard let options else { return }
        draft.fork = options.forks.first?.id ?? ""
        guard let receipt = options.scenarios.first(where: { $0.id == id })?.cohort else {
            if id == "current" { draft.kind = "operating_on" }
            return
        }
        let d = receipt.definition
        draft.fork = d.source_fork; draft.purpose = d.purpose; draft.kind = d.question.kind; draft.unknown = d.unknown
        draft.start = d.question.date?.text ?? d.question.start?.text ?? ""; draft.end = d.question.end?.text ?? ""
        draft.explicit = d.selected_features != nil; draft.ids = d.selected_features?.joined(separator: "\n") ?? ""
        inspect(after: nil)
    }
    func inspect(after: String?) {
        guard let options, let owner, owns(owner, options.revision), document.terrainRequests.register(io) else {
            note = "Reload the saved scenarios for the current document."; return
        }
        let engine = document.engine, id = draft.id
        do {
            let control = try TerrainOperationControl()
            io.start(cancelPreparation: { control.cancel() }, prepare: {
                try decodeCohort(CohortInspection.self, engine.inspectObserverScenario(id: id, after: after, control: control))
            }, apply: { [weak self] r in
                guard let self, self.owns(owner, r.revision), r.revision == options.revision else { return }
                self.inspection = r; self.note = r.current ? "Saved membership is current." : "Saved membership is stale. Review a new generation before analysis."
            }, failure: { [weak self] in self?.note = tableErrorMessage($0) })
        } catch { note = tableErrorMessage(error) }
    }
    func auditSelection() -> SourceAuditSelection? {
        guard let owner, let r = inspection, owns(owner,r.revision) else { note = "Reload the saved scenario before auditing it."; return nil }
        return SourceAuditSelection(id: draft.id, scope: AttributeReadScope(history:owner,revision:r.revision))
    }
    func prepare() {
        invalidate()
        guard let owner, let options, options.saved, owns(owner,options.revision), !document.isLocked,
              document.terrainRequests.register(io) else { note = "Reload the editable document and its saved visibility settings."; return }
        let engine = document.engine
        do {
            let json = try draft.request(options.revision), control = try TerrainOperationControl()
            try engine.setTerrainWritable(writable: true)
            io.start(cancelPreparation: { control.cancel() }, prepare: {
                let p = try engine.prepareObserverScenario(requestJson: json, history: owner, control: control)
                return (p, try decodeCohort(CohortReview.self, p.previewJson()))
            }, apply: { [weak self] p, r in
                guard let self, self.owns(owner,r.revision), !self.document.isLocked else { try? p.discard(); return }
                self.staged = p; self.review = r; self.note = ""
            }, failure: { [weak self] in self?.note = tableErrorMessage($0) })
        } catch { note = tableErrorMessage(error) }
    }
    func accept() {
        guard let review, let staged, let owner, !document.isLocked, owns(owner,review.revision)
        else { invalidate(); note = "Reload and review the current membership."; return }
        do {
            let a = try document.beginNativeEngineEdit(expectedHistory: owner)
            defer { a.finish() }
            _ = try document.engine.commitObserverScenarioNative(admission: a, preview: staged, digest: review.digest)
            document.registerEngineUndo(actionName: "Save observer scenario"); document.changed(); load(draft.id)
        } catch { invalidate(); note = tableErrorMessage(error) }
    }
}
struct ObserverScenarioSheet: View {
    let document: MapDocument
    @Environment(\.dismiss) private var dismiss
    @State private var referenceSources = false
    @State private var auditSelection: SourceAuditSelection?
    @State private var editor: ScenarioEditor
    init(document: MapDocument) { self.document = document; _editor = State(initialValue: ScenarioEditor(document)) }
    private func field<T>(_ key: WritableKeyPath<ScenarioDraft,T>) -> Binding<T> {
        Binding(get: { editor.draft[keyPath:key] }, set: { editor.invalidate(); editor.note = ""; editor.draft[keyPath:key] = $0 })
    }
    var body: some View {
        VStack(alignment:.leading,spacing:10) {
            Text("Observer scenarios").font(.title2)
            ScrollView {
                VStack(alignment:.leading,spacing:10) {
                    Button("Montana Season Sources…") { referenceSources = true }
                    Menu("Load scenario") {
                        ForEach(editor.options?.scenarios ?? []) { s in Button(s.id) { editor.choose(s.id) } }
                        Button("New scenario") { editor.choose("") }
                    }
                    TextField("Stable scenario ID",text:field(\.id))
                    Picker("Editable point layer",selection:field(\.fork)) {
                        Text("Choose a layer").tag("")
                        ForEach(editor.options?.forks ?? []) { Text($0.name).tag($0.id) }
                    }
                    TextField("Purpose and evidence scope",text:field(\.purpose),axis:.vertical)
                    Picker("Select sites by",selection:field(\.kind)) {
                        Text("All documented sites").tag("all_documented_sites"); Text("Standing in a cited observation").tag("standing_in_observation")
                        Text("Verified operating on a date").tag("operating_on"); Text("Operating during a period (union)").tag("operating_during")
                    }
                    if editor.draft.kind.hasPrefix("operating_") {
                        TextField("Date or period start (YYYY-MM-DD)",text:field(\.start))
                        if editor.draft.kind == "operating_during" { TextField("Period end (inclusive)",text:field(\.end)) }
                    }
                    Picker("Insufficient evidence",selection:field(\.unknown)) {
                        Text("Keep uncertain").tag("keep_uncertain"); Text("Exclude with reason").tag("exclude_with_reason")
                    }
                    Toggle("Limit to explicitly selected local feature IDs",isOn:field(\.explicit))
                    if editor.draft.explicit { TextField("One feature ID per line",text:field(\.ids),axis:.vertical) }
                    Text("Each physical site counts once. Possible duplicates require review.").font(.caption)
                    if let counts = editor.review?.receipt ?? editor.inspection?.receipt {
                        Text("\(counts.included) included · \(counts.excluded) excluded · \(counts.uncertain) uncertain").font(.headline)
                        Text("Source revision \(counts.source_revision)")
                    }
                    if let review = editor.review {
                        Toggle("Show changed membership or evidence only",isOn: Binding(get:{editor.changedOnly},set:{editor.changedOnly=$0;editor.pageIndex=0}))
                        let rows = editor.changedOnly ? review.rows.filter(\.changed) : review.rows
                        let page = Array(rows.dropFirst(editor.pageIndex).prefix(50))
                        members(page)
                        HStack {
                            Button("Previous 50") { editor.pageIndex = max(0,editor.pageIndex-50) }.disabled(editor.pageIndex == 0)
                            Button("Next 50") { editor.pageIndex += 50 }.disabled(editor.pageIndex+50 >= rows.count)
                        }
                        if !review.removed_ids.isEmpty { Text("Removed local IDs · " + review.removed_ids.joined(separator:", ")).textSelection(.enabled) }
                    } else if let inspection = editor.inspection {
                        Button("Audit Sources…") { auditSelection = editor.auditSelection() }
                        members(inspection.page.rows)
                        if let next = inspection.page.next { Button("Next 50 saved records") { editor.inspect(after:next) } }
                    }
                }.frame(maxWidth:.infinity,alignment:.leading)
            }
            if !editor.note.isEmpty { Text(editor.note).textSelection(.enabled) }
            HStack {
                Button("Close") { dismiss() }; Button("Reload") { editor.load(editor.draft.id) }
                Spacer()
                if editor.io.isLoading { Button("Stop") { editor.invalidate() } }
                else if editor.review != nil { Button("Save Reviewed Scenario") { editor.accept() }.disabled(document.isLocked) }
                else { Button("Review Membership") { editor.prepare() }.disabled(document.isLocked || editor.options?.saved != true || editor.draft.fork.isEmpty) }
            }
        }.padding().frame(minWidth:540,minHeight:460,idealHeight:650)
        .sheet(isPresented:$referenceSources) { LookoutSeasonSourcesSheet(document:document) }
        .sheet(item: $auditSelection) { ObserverSourceAuditSheet(document:document, selection:$0) }
        .onAppear { editor.load() }.onDisappear { editor.invalidate() }
    }
    @ViewBuilder private func members(_ rows:[CohortMemberView])->some View {
        ForEach(rows) { row in
            DisclosureGroup(row.site_id + " · " + row.decision.membership.capitalized) {
                Text(row.decision.reason)
                Text("Local ID · " + row.local_feature_id)
                ForEach(row.decision.episode_ids,id:\.self) { Text("Episode · " + $0) }
                ForEach(row.decision.structure_ids,id:\.self) { Text("Structure · " + $0) }
                ForEach(row.decision.citation_ids,id:\.self) { Text("Citation · " + $0) }
            }.textSelection(.enabled)
        }
    }
}
