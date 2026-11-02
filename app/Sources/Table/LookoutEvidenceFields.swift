// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct LookoutDate: Codable, Equatable, Sendable {
    var year: Int
    var month, day: Int?
    var qualifier: String = "reported"
}

struct LookoutCitation: Codable, Equatable, Sendable {
    var citation = ""
    var url: String?
    var observed: LookoutDate?
    var confidence = "uncertain"
    var reviewer_note: String?
}
struct LookoutStructureEvidence: Codable, Equatable, Sendable {
    var status = "unknown"
    var as_of: LookoutDate?
    var citation_id = ""
}
struct LookoutEpisodeEvidence: Codable, Equatable, Sendable {
    var structure_id: String?
    var status = "unknown"
    var first_operated, last_operated, observed_on: LookoutDate?
    var continuous = false
    var citation_id = ""
}
struct LookoutHeightEvidence: Codable, Equatable, Sendable {
    var value: String?
    var unit = "unknown", reference = "unknown"
    var structure_id, episode_id: String?
    var citation_id = ""
}
struct LookoutEvidenceDraft: Codable, Equatable, Sendable {
    var site_id: String
    var duplicate_candidate_of, reviewer_note: String?
    var citations: [String: LookoutCitation] = [:]
    var structures: [String: LookoutStructureEvidence] = [:]
    var episodes: [String: LookoutEpisodeEvidence] = [:]
    var heights: [String: LookoutHeightEvidence] = [:]
}
struct SavedLookoutBinding: Decodable, Sendable {
    struct Correction: Decodable, Sendable {
        let previous_geometry_wkt, corrected_geometry_wkt, reason, citation_id: String
    }
    struct Reason: Decodable, Sendable { let reason, citation_id: String }
    struct Reconciliation: Decodable, Sendable {
        let previous_generation, incoming_generation: String
        let previous_records, incoming_records: [String: String]
        let decision: Reason
    }
    let record: LookoutEvidenceDraft
    let original_generation: String
    let original_records: [String: String]
    let corrections: [Correction]
    let reconciliations: [Reconciliation]
}
extension Binding where Value == String? {
    var evidenceText: Binding<String> {
        Binding<String>(get: { wrappedValue ?? "" }, set: { wrappedValue = $0.isEmpty ? nil : $0 })
    }
}
private struct LookoutDateField: View {
    let name: String
    let entryID: String
    @Binding var date: LookoutDate?
    // Retain malformed input until corrected; a partial date never becomes a valid interval.
    @State private var text = ""
    @State private var qualifier = "reported"
    @Binding var invalid: Set<String>
    private var valid: Bool { text.isEmpty || parsed != nil }
    private var parsed: LookoutDate? {
        let parts = text.split(separator: "-", omittingEmptySubsequences: false)
        guard (1...3).contains(parts.count), parts[0].count == 4,
              parts.allSatisfy({ !$0.isEmpty && $0.utf8.allSatisfy { (48...57).contains($0) } }),
              let y = Int(parts[0]), y > 0 else { return nil }
        let m = parts.count > 1 ? Int(parts[1]) : nil
        let d = parts.count > 2 ? Int(parts[2]) : nil
        guard parts.dropFirst().allSatisfy({ $0.count == 2 }), m.map({(1...12).contains($0)}) ?? true,
              d.map({(1...31).contains($0)}) ?? true else { return nil }
        return LookoutDate(year: y, month: m, day: d, qualifier: qualifier)
    }
    private func sync() {
        if valid { invalid.remove(entryID + name); date = parsed } else { invalid.insert(entryID + name) }
    }
    var body: some View {
        HStack {
            TextField(name + " (YYYY, YYYY-MM or YYYY-MM-DD)", text: $text)
            Picker(name + " precision", selection: $qualifier) {
                ForEach(["reported", "approximate", "before", "after"], id: \.self) { Text($0.capitalized).tag($0) }
            }.labelsHidden().accessibilityLabel(name + " qualifier")
        }
        .onAppear {
            if let date {
                text = String(format: "%04d", date.year) + [date.month,date.day].compactMap { $0.map { String(format: "-%02d",$0) } }.joined()
                qualifier = date.qualifier
            } else { text = ""; qualifier = "reported" }
        }
        .onChange(of: text) { _, _ in sync() }
        .onChange(of: qualifier) { _, _ in sync() }
        if !valid { Text("Enter a year with an optional month and day.").foregroundStyle(.red) }
    }
}

private struct EvidenceEntries<Row, Editor: View>: View {
    let title: String
    @Binding var items: [String: Row]
    let empty: Row
    @ViewBuilder let editor: (String, Binding<Row>) -> Editor
    @State private var newID = ""
    var body: some View {
        DisclosureGroup(title + " (" + String(items.count) + ")") {
            ForEach(items.keys.sorted(), id: \.self) { id in
                DisclosureGroup(id) {
                    editor(id, Binding(get: { items[id] ?? empty }, set: { items[id] = $0 }))
                }
            }
            HStack {
                TextField("New " + title.lowercased() + " ID", text: $newID)
                Button("Add") { items[newID] = empty; newID = "" }
                    .disabled(newID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || items[newID] != nil)
            }
        }
    }
}
private func choices(_ name: String, _ selection: Binding<String>, _ values: [String]) -> some View {
    Picker(name, selection: selection) {
        ForEach(values, id: \.self) { v in Text(v.replacingOccurrences(of: "_", with: " ").capitalized).tag(v) }
    }
}
private func reference(_ name: String, _ selection: Binding<String>, _ keys: [String]) -> some View {
    Picker(name, selection: selection) {
        Text("Choose…").tag("")
        ForEach(keys.sorted(), id: \.self) { Text($0).tag($0) }
    }
}
struct LookoutEvidenceFields: View {
    @Binding var draft: LookoutEvidenceDraft
    @Binding var invalidDates: Set<String>
    var body: some View {
        TextField("Physical site ID", text: $draft.site_id)
        TextField("Possible duplicate of site ID", text: $draft.duplicate_candidate_of.evidenceText)
        TextField("Reviewer note", text: $draft.reviewer_note.evidenceText, axis: .vertical)
        EvidenceEntries(title: "Citations", items: $draft.citations, empty: LookoutCitation()) { id, row in
            TextField("Source citation", text: row.citation, axis: .vertical)
            TextField("Source URL", text: row.url.evidenceText)
            if let address = row.url.wrappedValue, let url = URL(string: address),
               ["http","https"].contains(url.scheme?.lowercased() ?? "") { Link("Open cited source", destination: url) }
            choices("Confidence", row.confidence, ["documented","probable","uncertain"])
            LookoutDateField(name: "Source observation", entryID: id, date: row.observed, invalid: $invalidDates)
            TextField("Source note", text: row.reviewer_note.evidenceText)
        }
        EvidenceEntries(title: "Structures", items: $draft.structures, empty: LookoutStructureEvidence()) { id, row in
            choices("Structure status", row.status, ["standing","destroyed","removed","replaced","unknown"])
            LookoutDateField(name: "Structure status as of", entryID: id, date: row.as_of, invalid: $invalidDates)
            reference("Structure citation", row.citation_id, Array(draft.citations.keys))
        }
        EvidenceEntries(title: "Operating episodes", items: $draft.episodes, empty: LookoutEpisodeEvidence()) { id, row in
            choices("Operational status", row.status, ["staffed","standby","unstaffed","closed","unknown"])
            reference("Episode structure", row.structure_id.evidenceText, Array(draft.structures.keys))
            reference("Episode citation", row.citation_id, Array(draft.citations.keys))
            LookoutDateField(name: "Observed operating status", entryID: id, date: row.observed_on, invalid: $invalidDates)
            LookoutDateField(name: "First operated", entryID: id, date: row.first_operated, invalid: $invalidDates)
            LookoutDateField(name: "Last operated", entryID: id, date: row.last_operated, invalid: $invalidDates)
            Toggle("Source documents continuous operation between these boundaries", isOn: row.continuous)
        }
        EvidenceEntries(title: "Heights", items: $draft.heights, empty: LookoutHeightEvidence()) { id, row in
            TextField("Reported height (blank if unknown)", text: row.value.evidenceText)
            choices("Source unit", row.unit, ["unknown","metres","international_feet","us_survey_feet"])
            choices("Height reference", row.reference, ["unknown","ground_to_platform","ground_to_eye","platform_to_eye"])
            reference("Height structure", row.structure_id.evidenceText, Array(draft.structures.keys))
            reference("Height operating episode", row.episode_id.evidenceText, Array(draft.episodes.keys))
            reference("Height citation", row.citation_id, Array(draft.citations.keys))
        }
    }
}
