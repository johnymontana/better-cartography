// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The signed mirror is shown only to distinguish matching surveys. The
/// review does not contain temporary credentials or a delivery switch.
struct CatalogAerialSurvey: Decodable, Sendable {
    static let providerProfile = "naip-aws"
    static let survey2023 = "naip.co-2023-30cm"
    static let survey2021 = "naip.co-2021-60cm"
    static let editions = [survey2023, survey2021]

    struct Tile: Decodable, Sendable, Identifiable {
        let earthId, computerId, date: String
        let bbox: [Double]
        let gsdCm, epsg: Int
        var id: String { earthId }
    }
    let datasetId, deliveryHost, alternateHost, alternateAccess, cost, terms, policy: String
    let year: Int
    let priority: [Tile]
    let bands: [String]

    static func read(_ engine: Engine, dataset: String) throws -> Self {
        let json = try engine.catalogNaip(datasetId: dataset, rendered: false, nir: true)
        return try CatalogJSON.decode(Self.self, from: json)
    }
}

@MainActor
struct CatalogAerialReview: View {
    @Bindable var model: CatalogSearchModel
    let datasetID: String
    @State private var survey: CatalogAerialSurvey?
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Aerial imagery · Boulder", systemImage: "airplane").font(.headline)
            Picker("Survey", selection: Binding(get: { datasetID }, set: { model.reviewAlternative($0) })) {
                Text("2023 · 30 cm").tag(CatalogAerialSurvey.survey2023)
                Text("2021 · 60 cm").tag(CatalogAerialSurvey.survey2021)
            }.pickerStyle(.segmented)
            if let review = survey, review.datasetId == datasetID {
                Text("Red, green, blue and near infrared").bold()
                Text("Band 4 carries measurements. The RGB preview has no near infrared.").font(.callout)
                Text(review.policy)
                ForEach(review.priority) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(item.date) · \(item.gsdCm) cm · EPSG:\(item.epsg)")
                            .font(.subheadline.weight(.medium))
                        Text(item.earthId).font(.caption.monospaced()).textSelection(.enabled)
                        let coordinates = item.bbox.map { $0.formatted(.number.precision(.fractionLength(5))) }
                            .joined(separator: " · ")
                        Text(coordinates).font(.caption)
                            .accessibilityLabel("West, south, east and north bounds")
                            .accessibilityValue(coordinates)
                    }
                }
                if !model.isPlanning, let detail = model.plan?.requestedDetail { Text(detail).font(.callout) }
                GroupBox("Delivery") {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(review.deliveryHost).textSelection(.enabled)
                        Label(review.cost, systemImage: "creditcard").foregroundStyle(.orange)
                        Text(review.terms).font(.caption)
                        DisclosureGroup("Compare signed mirror") {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(review.alternateHost)
                                Text(review.alternateAccess)
                                ForEach(review.priority) { Text($0.computerId).font(.caption.monospaced()) }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            } else if failed {
                Text("Unable to review this survey. Check the edition and band request.").foregroundStyle(.secondary)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .task(id: datasetID) {
            failed = false
            do { survey = try CatalogAerialSurvey.read(model.document.engine, dataset: datasetID) }
            catch { survey = nil; failed = true }
        }
    }
}
