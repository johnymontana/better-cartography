// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The Sources list under the layer tree (#57, CAT-06; board 06's sidebar
/// "Sources"): every layer added from the catalog, with its provider and
/// release, from the engine's layer rows (`LayerSummary.source`). Clicking
/// one selects its layer, which shows its Source section in the inspector.
/// Nothing is shown while the map has no catalog layer.
struct LayerSourcesList: View {
    @Bindable var state: DocumentState
    let document: MapDocument
    var visibleIDs: Set<String>?

    @State private var expanded = true
    @State private var asOf = Int64(Date.now.timeIntervalSince1970)

    var body: some View {
        let sources = state.layers.filter { $0.source != nil && visibleIDs?.contains($0.id) != false }
        let cutoffs = Set(sources.compactMap { $0.source?.feedExpiresAt }).sorted()
        if !sources.isEmpty {
            DisclosureGroup(isExpanded: $expanded) {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 2) {
                        ForEach(sources, id: \.id) { layer in
                            if let source = layer.source {
                                Button {
                                    document.inspectStudioSource(layer.id)
                                } label: {
                                    HStack(spacing: 6) {
                                        Image(systemName: "arrow.down.circle")
                                            .foregroundStyle(.secondary)
                                        VStack(alignment: .leading, spacing: 0) {
                                            Text(layer.name).lineLimit(1)
                                            Text(Self.subtitle(source, at: asOf))
                                                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                        }
                                        Spacer(minLength: 0)
                                    }
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .padding(.vertical, 2)
                                .background(state.selectedLayerIDs == [layer.id] ? Color.accentColor.opacity(0.15) : .clear,
                                            in: RoundedRectangle(cornerRadius: 4))
                                .help("Added from the catalog: \(source.datasetId) \(source.releaseId)")
                                .accessibilityLabel("\(layer.name), \(Self.subtitle(source, at: asOf))")
                            }
                        }
                    }
                }
                .frame(height: min(132, CGFloat(sources.count) * 44))
                .padding(.top, 4)
            } label: {
                Text("Sources").font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .task(id: cutoffs) {
                // Repaint once per distinct expiry, even when no layer is selected.
                asOf = Int64(Date.now.timeIntervalSince1970)
                for end in cutoffs where end > asOf {
                    do {
                        try await Task.sleep(for: .seconds(max(0, Double(end) - Date.now.timeIntervalSince1970)))
                        try Task.checkCancellation()
                    } catch { return }
                    asOf = Int64(Date.now.timeIntervalSince1970)
                }
            }
        }
    }

    /// `<provider> · <release>`: the provider's name when the dataset is
    /// bundled, else its id.
    static func subtitle(_ source: LayerSourceSummary, at: Int64 = Int64(Date.now.timeIntervalSince1970)) -> String {
        if let end = source.feedExpiresAt {
            if end <= at { return "Stale · \(source.providerName ?? source.providerId)" }
            return "Expires \(CatalogFirmsReport.date(end))"
        }
        return "\(source.providerName ?? source.providerId) · \(source.releaseId)"
    }
}
