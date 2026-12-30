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
    var detail: String { "\(layer) · #\(feature)" }
    var spokenTarget: String { "\(name), \(layer), feature \(feature)" }
    func matches(_ input: String) -> Bool {
        let term = input.trimmingCharacters(in: .whitespacesAndNewlines)
        return term.isEmpty || name.localizedStandardContains(term) || detail.localizedStandardContains(term)
    }

    static func moving(_ selected: Int?, by delta: Int, in indices: [Int]) -> Int? {
        guard let selected else { return indices.first }
        guard let index = indices.firstIndex(of: selected) else { return nil }
        return indices[min(indices.count - 1, max(0, index + delta.signum()))]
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
                .onKeyPress(keys: [.upArrow, .downArrow]) { event in
                    guard event.modifiers.isEmpty,
                          (NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() != true else { return .ignored }
                    selection = LabelSearchRow.moving(selection, by: event.key == .upArrow ? -1 : 1, in: filtered.map(\.id))
                    return .handled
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
            Text("^[\(filtered.count) result](inflect: true) · ↑ ↓ to choose, Return to select")
                .foregroundStyle(.secondary).font(.callout)
        }
        .onAppear { searching = true }
    }
}
