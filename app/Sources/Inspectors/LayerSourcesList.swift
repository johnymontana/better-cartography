// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// One timer for the layer tree and Sources, including unselected layers.
/// A clock adjustment restarts the schedule even after the last expiry.
struct LayerFeedSchedule: Equatable {
    let cutoffs: [Int64]
    let clockRevision: Int

    @MainActor
    func observe(now: () -> TimeInterval = { Date.now.timeIntervalSince1970 },
                 sleep: @MainActor (TimeInterval) async throws -> Void = { try await Task.sleep(for: .seconds($0)) },
                 update: (Int64) -> Void) async {
        guard !cutoffs.isEmpty, !Task.isCancelled else { return }
        var current = now()
        update(Int64(current))
        for end in cutoffs {
            // A monotonic sleep can end before the wall-clock deadline.
            while current < Double(end) {
                do {
                    try await sleep(Double(end) - current)
                    try Task.checkCancellation()
                } catch { return }
                current = now()
                update(Int64(current))
            }
        }
    }
}

/// The Sources list under the layer tree (#57, CAT-06; board 06's sidebar
/// "Sources"): every layer added from the catalog, with its provider and
/// release, from the engine's layer rows (`LayerSummary.source`). Clicking
/// one selects its layer, which shows its Source section in the inspector.
/// Nothing is shown while the map has no catalog layer.
struct LayerSourcesList: View {
    @Bindable var state: DocumentState
    let document: MapDocument
    var visibleIDs: Set<String>?
    let asOf: Int64

    @State private var expanded = true

    var body: some View {
        let sources = state.layers.filter { $0.source != nil && visibleIDs?.contains($0.id) != false }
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
