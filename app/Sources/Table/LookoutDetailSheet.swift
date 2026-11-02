// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

private struct LookoutInspection: Decodable, Sendable {
    struct Page: Decodable, Sendable {
        let feature: GeographicRecord?
        let evidence: SavedLookoutBinding?
        let flags, ids: [String]?
        let next: String?
    }
    let revision: UInt64
    let page: Page
}

struct LookoutDetailSheet: View {
    let document: MapDocument
    let selection: RepresentationSelection
    @Environment(\.dismiss) private var dismiss
    @State private var edit: GeographicEditorModel
    @State private var showSeasonSources = false
    @State private var read = MetadataRequest()
    @State private var feature = ""
    @State private var queue = "all"
    @State private var message = ""
    @State private var sourceText = ""
    @State private var ids: [String] = []
    @State private var next: String?
    @State private var flags: [String] = []
    @State private var saved: SavedLookoutBinding?
    @State private var point: GeographicRecord?
    @State private var revision: UInt64?
    @State private var draft = LookoutEvidenceDraft(site_id: "")
    @State private var baseline = LookoutEvidenceDraft(site_id: "")
    @State private var correctLocation = false
    @State private var x = ""
    @State private var y = ""
    @State private var correctionNote = ""
    @State private var correctionCitation = ""
    @State private var reconcile = false
    @State private var decision = ""
    @State private var decisionCitation = ""
    @State private var invalidDates = Set<String>()

    init(document: MapDocument, selection: RepresentationSelection) {
        self.document = document; self.selection = selection
        _edit = State(initialValue: GeographicEditorModel(document: document))
    }
    private var dirty: Bool { draft != baseline || !invalidDates.isEmpty || correctLocation || reconcile }
    private var owner: Bool {
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.sharesHistoryWith(other: selection.history)
    }
    private var locked: Bool { !owner || document.isLocked || document.state.isLocked(selection.layerID) }
    private func inspect(_ query: [String: Any], apply: @escaping @MainActor (LookoutInspection) -> Void) {
        guard owner, document.terrainRequests.register(read) else { return }
        let engine = document.engine, target = selection.layerID
        do {
            let json = String(decoding: try JSONSerialization.data(withJSONObject: query), as: UTF8.self)
            let control = try TerrainOperationControl()
            read.start(cancelPreparation: { control.cancel() }, prepare: {
                let reply = try engine.geographicInspection(layer: target, queryJson: json, control: control)
                return try JSONDecoder().decode(LookoutInspection.self, from: Data(reply.utf8))
            }, apply: { result in
                guard owner, engine.revision() == result.revision else { message = "The document changed. Reload the selected record."; return }
                message = ""; apply(result)
            }, failure: { message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    private func detail(_ id: String? = nil) {
        edit.invalidate()
        let query: [String: Any] = id.map { ["kind":"lookout","id":$0] } ??
            ["kind":"lookout_at_row","row_id":selection.rowid]
        inspect(query) { r in
            guard id != nil || r.revision == selection.revision else {
                message = "The table changed. Close this sheet and select the record again."
                return
            }
            revision = r.revision; point = r.page.feature; saved = r.page.evidence; flags = r.page.flags ?? []
            feature = r.page.feature?.id ?? id ?? ""
            draft = r.page.evidence?.record ?? LookoutEvidenceDraft(site_id: r.page.feature?.source_keys.first ?? feature)
            baseline = draft; invalidDates = []; sourceText = ""; correctLocation = false; reconcile = false
            x = ""; y = ""; correctionNote = ""; correctionCitation = ""; decision = ""; decisionCitation = ""
        }
    }
    private func list(after: String? = nil) {
        var query: [String: Any] = ["kind":"lookout_queue","filter":queue]
        if let after { query["after"] = after }
        inspect(query) { ids = $0.page.ids ?? []; next = $0.page.next }
    }
    private func prepare() {
        guard let revision, !locked, !read.isLoading, !feature.isEmpty, invalidDates.isEmpty else { return }
        do {
            let record = try JSONSerialization.jsonObject(with: JSONEncoder().encode(draft))
            var update: [String: Any] = ["feature_id":feature, "record":record]
            if correctLocation {
                guard let a = Double(x), let b = Double(y), a.isFinite, b.isFinite else {
                    message = "Enter two finite coordinates in the source CRS."; return
                }
                update["correction"] = ["source_xy":[a,b], "evidence":["reason":correctionNote,"citation_id":correctionCitation]] as [String:Any]
            }
            if reconcile { update["reconcile_source"] = ["reason":decision,"citation_id":decisionCitation] }
            edit.prepare(["kind":"curate_lookout","layer":selection.layerID,"update":update],
                         readScope: AttributeReadScope(history: selection.history, revision: revision))
        } catch { message = tableErrorMessage(error) }
    }
    @ViewBuilder private func citation(_ title: String, _ binding: Binding<String>) -> some View {
        Picker(title, selection: binding) {
            Text("Choose…").tag("")
            ForEach(draft.citations.keys.sorted(), id: \.self) { Text($0).tag($0) }
        }
    }
    @ViewBuilder private func originals(_ generation: String, _ keys: [String: String]) -> some View {
        ForEach(keys.keys.sorted(), id: \.self) { key in
            Button("Inspect original " + key) {
                inspect(["kind":"lookout_original","id":feature,"source_key":key,"generation":generation]) { r in
                    guard let row = r.page.feature else { return }
                    sourceText = ([row.geometry_wkt ?? "No geometry"] + row.attributes.keys.sorted().map { k in
                        k + " · " + (row.attributes[k].flatMap { $0 } ?? "NULL")
                    }).joined(separator: "\n")
                }
            }
        }
    }
    var body: some View {
        VStack(alignment: .leading) {
            Text("Lookout record details").font(.title2)
            Text(selection.layerName).foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    DisclosureGroup("Review queues") {
                        Picker("Queue", selection: $queue) {
                            ForEach(["all","missing_evidence","possible_contradiction","duplicate_candidate","source_changed"], id: \.self) {
                                Text($0.replacingOccurrences(of: "_", with: " ").capitalized).tag($0)
                            }
                        }.onChange(of: queue) { _, _ in ids = []; next = nil }
                        Button("List records") { list() }
                        ForEach(ids, id: \.self) { id in Button(id) { detail(id) }.buttonStyle(.borderless) }
                        if let next { Button("Next 50") { list(after: next) } }
                    }.disabled(dirty || read.isLoading)
                    if let point {
                        Text(point.geometry_wkt ?? "No geographic point").textSelection(.enabled)
                        Text("Source IDs · " + point.source_keys.joined(separator: ", ")).textSelection(.enabled)
                        if !flags.isEmpty { Text(flags.map { $0.replacingOccurrences(of: "_", with: " ") }.joined(separator: " · ")) }
                        Group {
                            Button("Cited Montana Season Observations…") { showSeasonSources = true }
                            LookoutEvidenceFields(draft: $draft, invalidDates: $invalidDates)
                            Toggle("Correct this geographic point", isOn: $correctLocation)
                            if correctLocation {
                                TextField("Source X / longitude", text: $x); TextField("Source Y / latitude", text: $y)
                                TextField("Reason for coordinate correction", text: $correctionNote)
                                citation("Correction citation", $correctionCitation)
                            }
                            if flags.contains("source_changed") {
                                Toggle("Reconcile the changed source with this physical site", isOn: $reconcile)
                                if reconcile {
                                    TextField("Reason for retaining the link", text: $decision)
                                    citation("Reconciliation citation", $decisionCitation)
                                }
                            }
                        }.disabled(locked || read.isLoading)
                    }
                    if let saved {
                        DisclosureGroup("Evidence history") {
                            originals(saved.original_generation, saved.original_records)
                            ForEach(saved.corrections.indices, id: \.self) { i in
                                let c = saved.corrections[i]
                                Text(c.previous_geometry_wkt + " → " + c.corrected_geometry_wkt + "\n" + c.reason + " · " + c.citation_id)
                            }
                            ForEach(saved.reconciliations.indices, id: \.self) { i in
                                let r = saved.reconciliations[i]
                                Text(r.decision.reason + " · " + r.decision.citation_id)
                                originals(r.previous_generation, r.previous_records)
                                originals(r.incoming_generation, r.incoming_records)
                            }
                            Text(sourceText).textSelection(.enabled)
                        }
                    }
                }.id(feature).frame(maxWidth: .infinity, alignment: .leading)
            }
            if !message.isEmpty { Text(message).textSelection(.enabled) }
            if !edit.message.isEmpty { Text(edit.message).textSelection(.enabled) }
            if let preview = edit.review {
                Text("Reviewed changes for " + draft.site_id + " · " + preview.affected.joined(separator: ", ")).lineLimit(3)
                Button("Apply Reviewed Evidence") {
                    if edit.accept(undoName: "Edit lookout evidence") { detail(feature) }
                }.disabled(locked || read.isLoading)
            }
            HStack {
                Button("Close") { dismiss() }.disabled(dirty)
                Button(dirty ? "Discard Changes and Reload" : "Reload") { detail(feature.isEmpty ? nil : feature) }
                Spacer()
                if read.isLoading || edit.io.isLoading {
                    Button("Stop") { read.cancel(); edit.invalidate() }
                } else {
                    Button("Review Changes") { prepare() }.disabled(!dirty || locked || read.isLoading || point == nil || !invalidDates.isEmpty)
                }
            }
        }
        .padding().frame(minWidth: 540, minHeight: 440, idealHeight: 640)
        .sheet(isPresented:$showSeasonSources) {
            LookoutSeasonSourcesSheet(document:document, sourceKeys:point?.source_keys ?? []) { observation, _, reason in
                guard owner, !locked, !read.isLoading, revision == document.engine.revision() else {
                    return "The document changed. Reload the lookout before attaching this source."
                }
                struct LinkDraft: Encodable {
                    let observation_id, identity_reason: String
                    let record: LookoutEvidenceDraft
                }
                do {
                    let data = try JSONEncoder().encode(LinkDraft(observation_id:observation.id,identity_reason:reason,record:draft))
                    let proposed = try document.engine.previewLookoutSeasonLink(draftJson:String(decoding:data,as:UTF8.self))
                    draft = try JSONDecoder().decode(LookoutEvidenceDraft.self,from:Data(proposed.utf8))
                    return nil
                } catch { return tableErrorMessage(error) }
            }
        }
        .interactiveDismissDisabled(dirty)
        .onAppear { edit.layer = selection.layerID; detail() }
        .onDisappear { read.cancel(); edit.invalidate() }
        .onChange(of: draft) { _, _ in edit.invalidate() }
        .onChange(of: [String(correctLocation),x,y,correctionNote,correctionCitation,String(reconcile),decision,decisionCitation]) { _, _ in edit.invalidate() }
        .onChange(of: invalidDates) { _, _ in edit.invalidate() }
        .onChange(of: document.state.refreshGeneration) { _, _ in
            if let revision, revision != document.engine.revision() {
                edit.invalidate(); message = "The map changed. Reload this record before reviewing another edit."
            }
        }
    }
}
