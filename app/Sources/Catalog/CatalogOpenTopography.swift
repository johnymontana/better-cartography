// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The host never turns a local account name into commercial entitlement.
struct CatalogOpenTopographyReview: Codable, Equatable, Sendable {
    static let provider = "opentopography"
    static let dataset = "opentopography.usgs-1m"

    var checkedOn: String
    var product: String
    var catalogId: String
    var resolutionM: UInt64
    var outputFormats: [String]
    var limitKm2: UInt64
    var envelopeKm2: Double?
    var withinLimit: Bool?
    var estimatedRawBytes: UInt64?
    var profilePresent: Bool?
    var eligible: Bool
    var access: String
    var quota: String
    var processing: String
    var directDatasetId: String
    var apiDocumentation: String
}

extension CatalogSearchModel {
    /// An Assistant proposal pins the result list to OpenTopography. Only
    /// the explicit direct-provider action can replace that scope here.
    func reviewDirectUSGS() {
        guard selectedDatasetId == CatalogOpenTopographyReview.dataset,
              let id = plan?.opentopography?.directDatasetId, id == CatalogSurveyChoice.dataset else { return }
        if !isSearching, visibleHits.contains(where: { $0.datasetId == id }) {
            select(id)
        } else {
            reviewSavedSource(id)
        }
    }
}

@MainActor
struct CatalogOpenTopographyCard: View {
    let review: CatalogOpenTopographyReview
    let reviewDirect: () -> Void

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                Label("Commercial access disabled", systemImage: "lock.fill")
                    .font(.headline).foregroundStyle(.orange)
                Text(review.access)
                Divider()
                LabeledContent("Request limit", value: "\(review.limitKm2) km²")
                if let km2 = review.envelopeKm2, let within = review.withinLimit {
                    LabeledContent("WGS 84 envelope", value: "≈ \(km2.formatted(.number.precision(.fractionLength(3)))) km²")
                    Label(within ? "Within the estimated area limit" : "Above limit. Choose a smaller extent.",
                          systemImage: within ? "checkmark.circle" : "exclamationmark.triangle")
                    if let bytes = review.estimatedRawBytes {
                        LabeledContent("Raw Float32 estimate", value: CatalogText.bytes(bytes))
                    }
                } else {
                    Text("Choose an area with one valid WGS 84 bounding box.")
                }
                Text("The limit applies to the whole rectangle. Requests are never split.").foregroundStyle(.secondary)
                Divider()
                Text(review.quota)
                Text(review.processing)
                Button("Review USGS direct separately") { reviewDirect() }
                    .help("Keep the area and review the direct provider. Nothing is sent.")
                Text("Offline review · 0 calls · No charges or sign-up").font(.caption).foregroundStyle(.secondary)
            }
            .font(.callout).fixedSize(horizontal: false, vertical: true)
            .padding(6)
        } label: {
            Text("OpenTopography · USGS 1 m · Review eligibility").font(.headline)
        }
    }
}

@MainActor
struct CatalogOpenTopographyInspector: View {
    let plan: CatalogAcquisitionPlan
    let review: CatalogOpenTopographyReview
    private var profile: String {
        let accounts = CatalogConnections.shared
        if accounts.primeError != nil { return "Could not read Keychain" }
        return accounts.isConnected(providerProfile: CatalogOpenTopographyReview.provider) || review.profilePresent == true
            ? "Present · eligibility unverified" : "None listed"
    }

    var body: some View {
        Form {
            Section("Eligibility review") {
                LabeledContent("Product", value: review.product)
                LabeledContent("Catalog record", value: review.catalogId)
                LabeledContent("Upstream edition", value: "Unverified")
                LabeledContent("Resolution", value: "\(review.resolutionM) m nominal")
                LabeledContent("API formats", value: review.outputFormats.joined(separator: ", "))
                LabeledContent("Keychain profile", value: profile)
                Text("No key is used. Add and refresh are disabled.").font(.caption).foregroundStyle(.secondary)
            }
            Section("Extent") {
                LabeledContent("Area", value: plan.area.kind.title)
                Text(CatalogText.area(plan.area)).textSelection(.enabled)
                Text(plan.destination.sends).font(.caption).foregroundStyle(.secondary)
            }
            Section("Access and terms") {
                LabeledContent("Checked", value: review.checkedOn)
                Text(review.apiDocumentation).textSelection(.enabled)
                if let terms = plan.licence.url { Text(terms).textSelection(.enabled) }
                Text("An approved source must identify the edition and validate the coordinate system, vertical datum, height units and coverage.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}
