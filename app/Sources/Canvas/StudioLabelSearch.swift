// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// IDs refer only to indices in one immutable list of placed names.
/// Two placements of the same feature must remain separate rows.
struct LabelSearchRow: Identifiable {
    let id: Int
    let name, layer: String
    let feature: Int64
    init(index: Int, name: String, layer: String, feature: Int64) {
        id = index
        self.name = name
        self.layer = layer
        self.feature = feature
    }
    var occurrence: Int?
    var detail: String { "\(layer) · #\(feature)" + (occurrence.map { " · Copy \($0)" } ?? "") }
    var spokenTarget: String {
        "\(name), \(layer), feature \(feature)" + (occurrence.map { ", copy \($0)" } ?? "")
    }

    static func distinguish(_ rows: [Self]) -> [Self] {
        struct Feature: Hashable { let layer: String; let id: Int64 }
        let keys = rows.map { Feature(layer: $0.layer, id: $0.feature) }
        let counts = keys.reduce(into: [Feature: Int]()) { $0[$1, default: 0] += 1 }
        var occurrences: [Feature: Int] = [:]
        return zip(rows, keys).map { row, key in
            guard counts[key, default: 0] > 1 else { return row }
            var copy = row
            occurrences[key, default: 0] += 1
            copy.occurrence = occurrences[key]
            return copy
        }
    }

    func matches(_ input: String) -> Bool {
        let term = input.trimmingCharacters(in: .whitespacesAndNewlines)
        return term.isEmpty || name.localizedStandardContains(term) || detail.localizedStandardContains(term)
    }

}

/// The AppKit sheet owns Return and Escape. The native list supplies row
/// selection to VoiceOver without exposing the Metal view's drawing quads.
struct StudioLabelSearch: View {
    let rows: [LabelSearchRow]
    let update: (Int?) -> Void
    @State private var query = ""
    @State private var selection: Int?
    @FocusState private var searching: Bool

    var body: some View {
        let filtered = rows.filter { $0.matches(query) }
        VStack(alignment: .leading, spacing: 6) {
            TextField("Name, layer or feature ID", text: $query)
                .accessibilityLabel("Find a visible label")
                .focused($searching)
                .onChange(of: query, initial: true) {
                    selection = filtered.first?.id
                    update(selection)
                }
            ScrollViewReader { proxy in
                List(filtered, selection: $selection) { row in
                    HStack {
                        Text(row.name).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Text(row.detail).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                    .help(row.spokenTarget)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(row.spokenTarget)
                    .accessibilityAddTraits(selection == row.id ? .isSelected : [])
                    .tag(row.id)
                }
                .listStyle(.bordered)
                .accessibilityLabel("Visible labels")
                .overlay { if filtered.isEmpty { Text("No matching labels").foregroundStyle(.secondary) } }
                .onChange(of: selection) {
                    update(selection)
                    if let selection { proxy.scrollTo(selection) }
                }
            }
            Text("^[\(filtered.count) result](inflect: true) · Tab to list, ↑ ↓ to choose, Return to select")
                .foregroundStyle(.secondary).font(.callout)
        }
        .onAppear { searching = true }
    }
}
