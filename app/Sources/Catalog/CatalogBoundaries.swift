// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// One documented source treatment. Changing viewpoint selects a different
/// descriptor and invalidates the current plan before any new plan arrives.
struct CatalogBoundaryEdition: Codable, Equatable, Sendable {
    enum Viewpoint: String, Codable, Sendable {
        case census, gadm

        var title: String {
            switch self {
            case .census: "US Census Bureau as published"
            case .gadm: "GADM as published"
            }
        }
    }

    enum Geometry: String, Codable, Sendable {
        case full, simplified, unspecified
    }

    var country: String
    var level: String
    var source: String
    var year: Int?
    var buildDate: String?
    var viewpoint: Viewpoint
    var geometry: Geometry
    var identity: String
    var parent: String
    var name: String
    var credit: String?

    var referenceYear: String { year.map(String.init) ?? "Unknown" }
    var context: String { "\(country) · \(level) · \(referenceYear) · \(viewpoint.title)" }

    // The installed USA ADM1 editions are the complete selection for this
    // release. The user chooses a specific dataset. Nothing is downloaded.
    static let full = "gbopen.usa-adm1-full"
    static let simplified = "gbopen.usa-adm1-simplified"
    static let restricted = "gadm.usa-adm1"
    static let editions = [full, simplified, restricted]
}

@MainActor
extension CatalogCompareModel {
    func compareUSStates(area: CatalogAreaKind) {
        guard !isComparing else { return }
        clear()
        for id in CatalogBoundaryEdition.editions { add(id) }
        compare(area: area)
    }
}

@MainActor
struct CatalogBoundaryControls: View {
    let model: CatalogSearchModel
    let edition: CatalogBoundaryEdition

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Text("United States · \(edition.level)").font(.headline)
                Text("Reference year \(edition.referenceYear) · Built \(edition.buildDate ?? "unknown")")
                    .font(.callout).foregroundStyle(.secondary)
                Picker("Viewpoint", selection: Binding(
                    get: { edition.viewpoint },
                    set: { model.reviewAlternative($0 == .gadm ? CatalogBoundaryEdition.restricted : CatalogBoundaryEdition.full) }
                )) {
                    Text("US Census Bureau").tag(CatalogBoundaryEdition.Viewpoint.census)
                    Text("GADM 4.1 · Restricted").tag(CatalogBoundaryEdition.Viewpoint.gadm)
                }
                if edition.viewpoint == .census {
                    Picker("Geometry", selection: Binding(
                        get: { edition.geometry },
                        set: { model.reviewAlternative($0 == .full ? CatalogBoundaryEdition.full : CatalogBoundaryEdition.simplified) }
                    )) {
                        Text("Full").tag(CatalogBoundaryEdition.Geometry.full)
                        Text("Simplified").tag(CatalogBoundaryEdition.Geometry.simplified)
                    }
                    .pickerStyle(.segmented)
                }
                Text("ID \(edition.identity) · Parent \(edition.parent) · Name \(edition.name)")
                    .font(.caption).textSelection(.enabled)
                Text("Uses the source’s treatment of disputed areas. Turn off Clip to area to keep every unit.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if let credit = edition.credit {
                    Label(credit, systemImage: "text.quote").font(.caption)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                } else if let reason = model.descriptor?.unavailable {
                    Label(reason, systemImage: "exclamationmark.triangle")
                        .font(.caption).fixedSize(horizontal: false, vertical: true)
                    Button("Review gbOpen Instead") { model.reviewAlternative(CatalogBoundaryEdition.full) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(6)
        }
    }
}
