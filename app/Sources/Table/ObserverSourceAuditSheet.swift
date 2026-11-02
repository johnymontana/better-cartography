// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct SourceAuditSelection: Identifiable {
    let id: String
    let scope: AttributeReadScope
}
private struct AuditReply: Decodable, Sendable {
    struct Receipt: Decodable, Sendable {
        struct Definition: Decodable, Sendable { let purpose: String }
        let definition: Definition
        let generation: String
    }
    struct Counts: Decodable, Sendable {
        let included, excluded, uncertain, outside_selection: Int
        let no_cited_source, no_documented_dated_status, included_without_selected_height: Int
        let duplicate_candidates, potential_contradictions, sites_with_reconciliations, sites_with_location_corrections: Int
    }
    struct Row: Decodable, Identifiable, Sendable {
        struct Decision: Decodable, Sendable { let membership, reason: String }
        let local_feature_id, site_id: String
        let decision: Decision
        let evidence: SavedLookoutBinding?
        let flags: [String]
        let height_citation_id, geometry_wkt: String?
        let outside_selection: Bool
        var id: String { local_feature_id }
    }
    struct Page: Decodable, Sendable { let counts: Counts; let rows: [Row]; let next: String? }
    let scenario_id: String
    let revision: UInt64
    let current: Bool
    let declared_fallback_m: Double?
    let receipt: Receipt
    let page: Page
}

struct ObserverSourceAuditSheet: View {
    let document: MapDocument
    let selection: SourceAuditSelection
    @Environment(\.dismiss) private var dismiss
    @State private var request = MetadataRequest()
    @State private var result: AuditReply?
    @State private var filter = ""
    @State private var message = ""
    private func load(after: String? = nil) {
        request.cancel(); result = nil; message = ""
        let engine = document.engine, scope = selection.scope, id = selection.id
        let membership: String? = filter.isEmpty ? nil : filter
        guard !scope.history.isClosed(), engine.documentLifecycleControl().sharesHistoryWith(other: scope.history),
              engine.revision() == scope.revision, document.terrainRequests.register(request) else {
            message = "The map changed. Reopen the saved scenario to audit its current generation."; return
        }
        do {
            let control = try TerrainOperationControl()
            request.start(cancelPreparation: { control.cancel() }, prepare: {
                let json = try engine.auditObserverScenario(id: id, after: after, membership: membership, history: scope.history, control: control)
                return try JSONDecoder().decode(AuditReply.self, from: Data(json.utf8))
            }, apply: { reply in
                guard reply.revision == scope.revision, document.engine.revision() == scope.revision,
                      document.engine.documentLifecycleControl().sharesHistoryWith(other: scope.history) else {
                    message = "The map changed while reading the evidence. Reopen the source audit."; return
                }
                result = reply
            }, failure: { message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Audit sources · " + selection.id).font(.title2)
            Picker("Membership", selection: $filter) {
                Text("Every decision").tag(""); Text("Included").tag("included")
                Text("Excluded").tag("excluded"); Text("Uncertain").tag("uncertain")
            }.onChange(of: filter) { _, _ in load() }
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    if let result {
                        let c = result.page.counts
                        Text(result.receipt.definition.purpose)
                        Text(result.current ? "Current saved evidence" : "Stale generation · showing the last saved evidence").font(.headline)
                        Text("Generation " + result.receipt.generation).font(.caption)
                        Text("\(c.included) included · \(c.excluded) excluded · \(c.uncertain) uncertain")
                        Text("\(c.outside_selection) outside the explicit selection")
                        Text("\(c.no_cited_source) without a citation · \(c.no_documented_dated_status) without documented dated status")
                        Text("\(c.duplicate_candidates) possible duplicate sites · \(c.potential_contradictions) potential contradictions")
                        Text("\(c.sites_with_location_corrections) sites with corrected locations · \(c.sites_with_reconciliations) with reconciled source changes")
                        Text("\(c.included_without_selected_height) included sites without a uniquely applicable documented height")
                        if let h = result.declared_fallback_m { Text("Declared fallback eye height above ground · \(h.formatted()) m. Observer preparation records where it is used.") }
                        else { Text("No fallback eye height is declared.") }
                        Divider()
                        ForEach(result.page.rows) { row in AuditSite(row: row) }
                        if let next = result.page.next { Button("Next 25 sites") { load(after: next) } }
                    }
                    if !message.isEmpty { Text(message) }
                }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
            }
            HStack {
                Button("Close") { dismiss() }
                Button("First page") { load() }
                Spacer()
                if request.isLoading { Button("Stop") { request.cancel(); message = "Source audit stopped." } }
            }
        }.padding().frame(minWidth: 520, minHeight: 440)
        .onAppear { load() }.onDisappear { request.cancel() }
    }
}

private struct AuditSite: View {
    let row: AuditReply.Row
    private func display(_ date: LookoutDate?) -> String {
        guard let date else { return "unknown" }
        let parts = [String(format: "%04d",date.year)] + [date.month, date.day].compactMap { $0.map { String(format: "%02d",$0) } }
        return (date.qualifier == "reported" ? "" : date.qualifier + " ") + parts.joined(separator: "-")
    }
    var body: some View {
        DisclosureGroup(row.site_id + " · " + row.decision.membership.capitalized) {
            VStack(alignment: .leading, spacing: 6) {
                Text(row.decision.reason)
                Text("Local feature · " + row.id)
                if let geometry = row.geometry_wkt { Text(geometry) }
                if let binding = row.evidence {
                    let r = binding.record
                    if let note = r.reviewer_note { Text(note) }
                    if let duplicate = r.duplicate_candidate_of { Text("Possible duplicate of " + duplicate) }
                    ForEach(r.episodes.keys.sorted(), id: \.self) { id in
                        if let e = r.episodes[id] {
                            Text(id + " · " + e.status + " · " + (e.structure_id ?? "site") + " · " + e.citation_id)
                            if let observed = e.observed_on { Text("Observation · " + display(observed)) }
                            if e.first_operated != nil || e.last_operated != nil {
                                Text((e.continuous ? "Documented continuous interval · " : "Reported operating endpoints · ") + display(e.first_operated) + " to " + display(e.last_operated))
                            }
                        }
                    }
                    ForEach(r.structures.keys.sorted(), id: \.self) { id in
                        if let s = r.structures[id] { Text(id + " · " + s.status + " · " + display(s.as_of) + " · " + s.citation_id) }
                    }
                    ForEach(r.heights.keys.sorted(), id: \.self) { id in
                        if let h = r.heights[id] { Text(id + " · " + (h.value ?? "unknown") + " " + h.unit + " · " + h.reference + " · " + h.citation_id) }
                    }
                    if let selected = row.height_citation_id { Text("Selected height source · " + selected) }
                    ForEach(r.citations.keys.sorted(), id: \.self) { id in
                        if let c = r.citations[id] {
                            Text(id + " · " + c.citation + " · " + c.confidence)
                            if let note = c.reviewer_note { Text(note) }
                            if let text = c.url, let url = URL(string:text) { Link(text, destination:url) }
                        }
                    }
                    ForEach(binding.corrections.indices, id: \.self) { i in
                        let c = binding.corrections[i]
                        Text(c.previous_geometry_wkt + " → " + c.corrected_geometry_wkt + " · " + c.reason + " · " + c.citation_id)
                    }
                    ForEach(binding.reconciliations.indices, id: \.self) { i in
                        let r = binding.reconciliations[i]
                        Text("Reconciliation · " + r.decision.reason + " · " + r.decision.citation_id)
                    }
                } else { Text(row.outside_selection ? "Evidence was outside this selection." : "No curated evidence was saved for this site.") }
            }.frame(maxWidth:.infinity,alignment:.leading)
        }
    }
}
