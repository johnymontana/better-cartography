// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

struct CatalogOutdoorComparison: Decodable, Sendable {
    struct Listing: Decodable, Equatable, Sendable, Identifiable {
        enum Status: String, Decodable, Sendable {
            case unchecked, unavailable, empty
            case displayOnly = "display_only"
            case queryVerified = "query_verified"

            var title: String {
                switch self {
                case .unchecked: "Not yet checked"
                case .unavailable: "Unavailable"
                case .empty: "No features"
                case .displayOnly: "Display only"
                case .queryVerified: "Editable copy available"
                }
            }
        }

        let source: String
        let title: String
        let publisher: String
        let itemId: String
        let itemDate: String
        let serviceHost: String
        let server: String
        let layerId: UInt32
        let fields: [String]
        let evidence: String
        let disclaimer: String
        let checkedOn: String?
        let status: Status
        let message: String
        let datasetId: String?
        let releaseId: String?

        var id: String { source }
        var reviewID: String? {
            guard status == .queryVerified, let datasetId, !datasetId.isEmpty,
                  let releaseId, !releaseId.isEmpty else { return nil }
            return datasetId
        }
        var publicItem: URL? {
            guard itemId.count == 32, itemId.allSatisfy(\.isHexDigit) else { return nil }
            return URL(string: "https://www.arcgis.com/home/item.html?id=\(itemId)")
        }
    }

    let listings: [Listing]
    let access: String
    let overlap: String
}

/// Board 04, CAT-05A and CAT-07A/B. Starting a comparison only reads
/// session evidence. Each online inspection needs its own button press.
@MainActor @Observable
final class CatalogOutdoorReview {
    var report: CatalogOutdoorComparison?
    var selected = "usfs"
    var control: ServiceDescribeControl?
    var error: String?

    func load(_ engine: Engine, inspect: Bool = false) {
        guard control == nil else { return }
        let source = selected
        let ticket = ServiceDescribeControl()
        control = ticket
        error = nil
        Task {
            defer { if control === ticket { control = nil } }
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    let text = inspect
                        ? try engine.catalogInspectOutdoor(source: source, control: ticket)
                        : try engine.catalogOutdoors()
                    return try CatalogJSON.decode(CatalogOutdoorComparison.self, from: text)
                }.value
                guard control === ticket, !ticket.isCancelled() else { return }
                report = result
            } catch {
                guard control === ticket, !ticket.isCancelled() else { return }
                self.error = CatalogText.message(error)
            }
        }
    }

    func cancel() {
        guard let ticket = control else { return }
        ticket.cancel()
        control = nil
        // The engine may have recorded an inspection before Stop arrived.
        // Reload local evidence before offering an earlier edition again.
        report = nil
    }
}

extension CatalogSearchModel {
    /// Recheck the selected listing when handling Review Layers. A delayed
    /// button action must not open a different or superseded inspection.
    func reviewOutdoorLayers(_ reviewed: CatalogOutdoorComparison.Listing) {
        guard showingOutdoors, outdoors.control == nil, outdoors.error == nil,
              let id = reviewed.reviewID, let release = reviewed.releaseId,
              outdoors.report?.listings.first(where: { $0.id == outdoors.selected }) == reviewed
        else { return }
        showingOutdoors = false
        servicesDescribed(kind: "arcgis", selected: id, expectedRelease: release)
    }
}

@MainActor
struct CatalogOutdoorsSheet: View {
    let engine: Engine
    @Bindable var review: CatalogOutdoorReview
    let select: (CatalogOutdoorComparison.Listing) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Trails and Public Lands").font(.title2.bold())
            Text("Compare USFS, BLM and PAD-US").font(.headline)
            if let report = review.report {
                Text(report.access).font(.callout).foregroundStyle(.orange)
                HStack(alignment: .top, spacing: 16) {
                    ForEach(report.listings) { listing in
                        Button { review.selected = listing.id } label: {
                            VStack(alignment: .leading, spacing: 6) {
                                Label(listing.publisher, systemImage: listing.id == review.selected ? "checkmark.circle.fill" : "circle")
                                    .font(.headline).foregroundStyle(Color.accentColor)
                                Text(listing.title).font(.body.weight(.medium)).frame(minHeight: 36, alignment: .top)
                                Text(verbatim: "Item updated \(listing.itemDate)").font(.caption)
                                Text(listing.status.title).foregroundStyle(.secondary)
                            }
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(listing.id == review.selected ? Color.accentColor.opacity(0.1) : Color.secondary.opacity(0.06),
                                        in: RoundedRectangle(cornerRadius: 8))
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(listing.id == review.selected ? .isSelected : [])
                        .disabled(review.control != nil)
                    }
                }
                Text(report.overlap).font(.callout).foregroundStyle(.secondary)
                Divider()
                if let row = report.listings.first(where: { $0.id == review.selected }) {
                    details(row)
                }
            }
            Spacer(minLength: 0)
            if let error = review.error { Text(error).foregroundStyle(.orange) }
            HStack {
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
                if review.control != nil {
                    ProgressView().controlSize(.small)
                    Button("Stop") { review.cancel() }
                }
                Spacer()
                if let row = review.report?.listings.first(where: { $0.id == review.selected }) {
                    Button(row.status == .unavailable ? "Retry Inspection" : "Inspect Layer") {
                        review.load(engine, inspect: true)
                    }.disabled(review.control != nil)
                    if row.reviewID != nil {
                        Button("Review Layers") { select(row) }.disabled(review.control != nil || review.error != nil)
                    }
                } else if review.control == nil {
                    Button("Reload Comparison") { review.load(engine) }
                }
            }
        }
        .padding(22)
        .frame(width: 760, height: 620)
        .onAppear { review.load(engine) }
        .onDisappear { review.cancel() }
    }

    private func details(_ row: CatalogOutdoorComparison.Listing) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(verbatim: "\(row.server)/\(row.layerId)").font(.headline)
                    Text(verbatim: row.itemId).font(.caption.monospaced()).textSelection(.enabled)
                    Spacer()
                    if let target = row.publicItem {
                        Link(row.status == .displayOnly ? "View Display Map ↗" : "Publisher Record ↗", destination: target)
                    }
                }
                Text(row.evidence)
                Text(row.disclaimer).fontWeight(.medium)
                Text(verbatim: row.fields.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                if let date = row.checkedOn { Text(verbatim: "Service checked \(date)").font(.caption) }
                Text(row.message)
                Text("Inspect contacts www.arcgis.com and \(row.serviceHost) for metadata, counts and empty queries. Check terms and costs first. No credentials or map area are sent.")
                    .font(.callout).foregroundStyle(.secondary)
                if row.reviewID != nil {
                    Text("Review the licence and area before Add to Map. Printing requires permission and a visible page credit including these restrictions.").font(.callout)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
