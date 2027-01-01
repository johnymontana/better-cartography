// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import SwiftUI

struct CatalogCensusRequest: Encodable, Equatable, Sendable {
    var level: String
    var vintage: Int
    var product: String

    struct Table: Encodable, Equatable, Sendable {
        let level: String
        let vintage: Int
        let geoidTextWidth: Int?
        let hasMeasure: Bool
    }
    var table: Table?
}

struct CatalogCensusReview: Decodable, Sendable {
    struct Choice: Decodable, Identifiable, Sendable {
        let datasetId, product, label, coverage: String
        let bytes, features: Int
        var id: String { datasetId }
    }
    let level: String
    let vintage: Int
    let availableYears: [Int]
    let choices: [Choice]
    let selectedId, precision, statistics: String
    let tableCompatible: Bool
}

/// These are exactly the editions Rust verified for this level and vintage.
/// Changing the level or year starts a new review with the detailed edition.
@MainActor
struct CatalogCensusSection: View {
    let model: CatalogSearchModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Label("US Census", systemImage: "map").font(.headline)
                Picker("Geography", selection: Binding(
                    get: { model.censusRequest.level },
                    set: { model.reviewCensus(level: $0, year: model.censusRequest.vintage) }
                )) {
                    Text("Counties").tag("county")
                    Text("States").tag("state")
                }
                .pickerStyle(.segmented)
                if let review = model.censusReview {
                    Picker("Boundary year", selection: Binding(
                        get: { review.vintage },
                        set: { model.reviewCensus(level: review.level, year: $0) }
                    )) {
                        ForEach(review.availableYears, id: \.self) { year in
                            Text(String(year)).tag(year)
                        }
                    }
                    Text(review.precision)
                        .font(.callout).foregroundStyle(.secondary)
                    if review.choices.count == 1 {
                        Text("No generalized files are indexed for this year. Choose an earlier year to compare scales.")
                            .font(.callout)
                    }
                    ForEach(review.choices) { choice in
                        let selected = model.selectedDatasetId == choice.datasetId
                        Button { model.select(choice.datasetId) } label: {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(Color.accentColor)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(choice.label).font(.body.weight(.medium))
                                    let size = ByteCountFormatter.string(fromByteCount: Int64(choice.bytes), countStyle: .file)
                                    Text("\(choice.features) national features · \(size)")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer(minLength: 0)
                            }
                            .padding(8).contentShape(Rectangle())
                            .background(Color.accentColor.opacity(selected ? 0.12 : 0), in: .rect(cornerRadius: 8))
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(selected ? .isSelected : [])
                    }
                    if let choice = review.choices.first(where: { $0.datasetId == model.selectedDatasetId }) {
                        Text(choice.coverage).font(.callout)
                    }
                    Divider()
                    Label("Join statistics", systemImage: "tablecells").font(.headline)
                    Text(review.statistics).font(.callout).textSelection(.enabled)
                } else if let error = model.censusError {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Button("Review detailed boundaries") {
                        model.reviewCensus(level: model.censusRequest.level, year: model.censusRequest.vintage)
                    }
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(14)
        }
        .accessibilityLabel("US Census boundary comparison")
    }
}
