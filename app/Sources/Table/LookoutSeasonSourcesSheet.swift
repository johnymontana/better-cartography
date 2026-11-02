// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct LookoutSeasonManifest: Decodable {
    struct Source: Decodable {
        let title, url, locator, sha256, retrieved, limits: String
    }
    struct Fact: Decodable, Identifiable {
        struct Position: Decodable { let source, datum: String; let latitude, longitude: Double }
        let id, name, jurisdiction, source, status: String
        let year: Int
        let candidate_ids: [String]
        let start, end, state_lead, note: String?
        let position: Position?
    }
    let title, scope: String
    let gaps: [String]
    let sources: [String: Source]
    let observations: [Fact]
}

struct LookoutSeasonSourcesSheet: View {
    let document: MapDocument
    var sourceKeys: [String] = []
    var addToDraft: ((LookoutSeasonManifest.Fact, LookoutSeasonManifest.Source, String) -> String?)?
    @Environment(\.dismiss) private var dismiss
    @State private var manifest: LookoutSeasonManifest?
    @State private var selected = ""
    @State private var query = ""
    @State private var showAll = false
    @State private var reason = ""
    @State private var message = ""
    private var rows: [LookoutSeasonManifest.Fact] {
        (manifest?.observations ?? []).filter { row in
            (addToDraft == nil || showAll || row.candidate_ids.contains(where:sourceKeys.contains)) &&
            (query.isEmpty || row.name.localizedCaseInsensitiveContains(query) || String(row.year) == query)
        }
    }
    var body: some View {
        VStack(alignment:.leading,spacing:10) {
            Text("Montana season sources").font(.title2)
            if let manifest {
                Text(manifest.scope)
                DisclosureGroup("Coverage gaps") {
                    ForEach(manifest.gaps,id:\.self) { Text($0).frame(maxWidth:.infinity,alignment:.leading) }
                }
                if addToDraft != nil {
                    Toggle("Show observations beyond this point’s candidate IDs",isOn:$showAll)
                }
                TextField("Find a station or year",text:$query)
                Picker("Roster observation",selection:$selected) {
                    Text("Choose an observation").tag("")
                    ForEach(rows) { r in Text("\(r.year) · " + r.name).tag(r.id) }
                }.onChange(of:selected) { _,_ in reason = ""; message = "" }
                if rows.isEmpty { Text("No matching source observation. The published roster may omit this site.") }
                if let r = rows.first(where: { $0.id == selected }), let s = manifest.sources[r.source] {
                    ScrollView {
                        VStack(alignment:.leading,spacing:6) {
                            Text("\(r.year) · " + r.jurisdiction + " · " + r.status).font(.headline)
                            if let a = r.start, let b = r.end { Text("Reported staffed period · " + a + " through " + b) }
                            else { Text("Season-level observation. Individual watch dates are unspecified.") }
                            if let state = r.state_lead { Text("State identification lead · " + state) }
                            if !r.candidate_ids.isEmpty { Text("Possible GNIS identities · " + r.candidate_ids.joined(separator:", ")) }
                            if let note = r.note { Text(note) }
                            source(s)
                            if let p = r.position, let station = manifest.sources[p.source] {
                                Divider()
                                Text("Position evidence").font(.headline)
                                Text("\(p.latitude.formatted(.number.precision(.fractionLength(7)))), \(p.longitude.formatted(.number.precision(.fractionLength(7)))) · " + p.datum)
                                source(station)
                            }
                        }.frame(maxWidth:.infinity,alignment:.leading).textSelection(.enabled)
                    }
                    if let addToDraft {
                        TextField("Evidence that this record is the same physical lookout",text:$reason,axis:.vertical)
                        Button("Add Cited Observation to Draft") {
                            if let refusal = addToDraft(r,s,reason) { message = refusal }
                            else { dismiss() }
                        }.disabled(reason.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            if !message.isEmpty { Text(message).textSelection(.enabled) }
            Spacer(minLength:0)
            Button("Close") { dismiss() }
        }.padding().frame(minWidth:520,minHeight:440,idealHeight:640)
        .onAppear {
            do {
                let json = try document.engine.documentedLookoutSeasons()
                manifest = try JSONDecoder().decode(LookoutSeasonManifest.self, from:Data(json.utf8))
            } catch { message = tableErrorMessage(error) }
        }
    }
    @ViewBuilder private func source(_ s: LookoutSeasonManifest.Source) -> some View {
        Text(s.title); Text(s.locator); Text(s.limits)
        Text("Retrieved " + s.retrieved + " · SHA-256 " + s.sha256).font(.caption)
        if let url = URL(string:s.url) { Link(s.url,destination:url) }
    }
}
