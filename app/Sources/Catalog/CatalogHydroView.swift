// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The region selects an archive. The area inspector independently freezes
/// the features to keep. The displayed products come from the engine index.
enum CatalogHydroRegion: String, CaseIterable, Sendable {
    case af, ar, asRegion = "as", au, eu, gr, na, sa, si

    var title: String {
        switch self {
        case .af: "Africa"
        case .ar: "Arctic Canada"
        case .asRegion: "Asia"
        case .au: "Australasia"
        case .eu: "Europe and Middle East"
        case .gr: "Greenland"
        case .na: "North and Central America"
        case .sa: "South America"
        case .si: "Siberia"
        }
    }

    func ids(level: String) -> [String] {
        ["hydrosheds.rivers-\(rawValue)", "hydrosheds.basins-\(rawValue)-\(level)", "hydrosheds.lakes"]
    }
}

extension CatalogSearchModel {
    var hydroIDs: [String] { hydroRegion?.ids(level: hydroLevel) ?? [] }

    func chooseHydro(_ region: CatalogHydroRegion?, level: String) {
        guard collection == .hydrosheds else { return }
        let previous = selectedDatasetId
        hydroRegion = region
        hydroLevel = level
        let matches = visibleHits.map(\.datasetId)
        let family = previous?.split(separator: "-").first
        select(matches.first { $0.split(separator: "-").first == family } ?? matches.first)
    }

    var canCompareHydro: Bool {
        hydroIDs.count == 3 && hydroIDs.allSatisfy { id in visibleHits.contains { $0.datasetId == id } }
    }

    func compareHydro(using compare: CatalogCompareModel) {
        guard canCompareHydro else { return }
        compare.clear()
        for id in hydroIDs { compare.add(id) }
        compare.compare(area: areaKind)
    }
}

@MainActor
struct CatalogHydroView: View {
    @Bindable var model: CatalogSearchModel
    let compare: CatalogCompareModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Region", selection: Binding(
                get: { model.hydroRegion },
                set: { model.chooseHydro($0, level: model.hydroLevel) }
            )) {
                Text("Select a region").tag(CatalogHydroRegion?.none)
                ForEach(CatalogHydroRegion.allCases, id: \.self) { region in
                    Text(region.title).tag(Optional(region))
                }
            }
            Picker("Basin level", selection: Binding(
                get: { model.hydroLevel },
                set: { model.chooseHydro(model.hydroRegion, level: $0) }
            )) {
                Text("06").tag("06")
                Text("12").tag("12")
            }.pickerStyle(.segmented)
            Text("Choose a regional archive, then set the area to keep. Lakes use global pour points. Links between products are unverified.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button("Compare HydroSHEDS Products") { model.compareHydro(using: compare) }
                .disabled(!model.canCompareHydro || compare.isComparing)
                .help("Compare rivers, the selected basin level and lake outlets for the same area")
        }.padding(12)
    }
}
