import AppKit
import SwiftUI

// MARK: - Catalog content (cached descriptors; fictional counts and estimates)

enum CatalogCollection: String, CaseIterable, Identifiable, Hashable {
    case suggested, places, buildings, transportation, base, divisions, addresses, elevation, naturalEarth, local
    var id: String { rawValue }

    var title: String {
        switch self {
        case .suggested: "Suggested for This Map"
        case .places: "Places"
        case .buildings: "Buildings"
        case .transportation: "Transportation"
        case .base: "Base"
        case .divisions: "Divisions"
        case .addresses: "Addresses"
        case .elevation: "Elevation"
        case .naturalEarth: "Natural Earth"
        case .local: "Project Folder"
        }
    }

    var symbol: String {
        switch self {
        case .suggested: "sparkles"
        case .places: "mappin.and.ellipse"
        case .buildings: "building.2"
        case .transportation: "road.lanes"
        case .base: "water.waves"
        case .divisions: "map"
        case .addresses: "signpost.right"
        case .elevation: "mountain.2"
        case .naturalEarth: "globe.europe.africa"
        case .local: "folder"
        }
    }

    static let overture: [CatalogCollection] = [.places, .buildings, .transportation, .base, .divisions, .addresses]
    static let openData: [CatalogCollection] = [.elevation, .naturalEarth]
}

struct ElevationFacts {
    let surface: String
    let vertical: String
    let native: String
    let delivered: String
}

struct Dataset: Identifiable, Hashable {
    enum LicenseStatus { case known, check, varies }

    let id: String
    let collection: CatalogCollection
    let title: String
    let path: String
    let provider: String
    let geometry: String
    let symbol: String
    let tint: Color
    let license: String
    let licenseStatus: LicenseStatus
    let attribution: String
    let coverage: String
    let detail: String
    let estimate: String
    let downloadKB: Int
    let columns: [(String, String)]
    let sample: [[String]]
    let location: String
    let layer: LayerID?
    let summary: String
    /// Release shown on the card and pinned in the plan.
    var release: String = "Unknown in descriptor"
    /// Elevation-specific facts the card must show (CAT-02).
    var elevation: ElevationFacts? = nil
    /// Name of the connection profile this source needs; nil for anonymous sources.
    var credentialProfile: String? = nil
    /// A file on this Mac: importing it sends nothing over the network.
    var isLocal = false
    /// What the request discloses (CAT-03).
    var sends = "HTTPS byte-range requests"

    static func == (a: Dataset, b: Dataset) -> Bool { a.id == b.id }
    func hash(into h: inout Hasher) { h.combine(id) }
}

enum Catalog {
    private static let base: [Dataset] = [
        Dataset(id: "overture.places", collection: .places, title: "Places", path: "theme=places / type=place",
                provider: "Overture Maps Foundation", geometry: "Points", symbol: "mappin.and.ellipse",
                tint: Color(red: 0.86, green: 0.47, blue: 0.12),
                license: "CDLA Permissive 2.0", licenseStatus: .known, attribution: "© Overture Maps Foundation",
                coverage: "Global", detail: "Point locations; positional accuracy varies by source",
                estimate: "≈ \(Overture.places.count) features", downloadKB: 38,
                columns: [("id", "VARCHAR"), ("names.primary", "VARCHAR"), ("categories.primary", "VARCHAR"),
                          ("confidence", "DOUBLE"), ("websites", "VARCHAR[]"), ("sources", "STRUCT[]"), ("geometry", "GEOMETRY (Point)")],
                sample: Overture.places.prefix(4).map { [$0.id, $0.name, $0.category, String(format: "%.2f", $0.confidence)] },
                location: "\(Overture.bucket)/theme=places/type=place/*.parquet", layer: .overturePlaces,
                summary: "Points of interest with names, categories and a confidence score."),
        Dataset(id: "overture.buildings", collection: .buildings, title: "Buildings", path: "theme=buildings / type=building",
                provider: "Overture Maps Foundation", geometry: "Polygons", symbol: "building.2",
                tint: Color(red: 0.42, green: 0.38, blue: 0.36),
                license: "ODbL 1.0", licenseStatus: .known, attribution: "© OpenStreetMap contributors, Overture Maps Foundation",
                coverage: "Global", detail: "Footprints; heights where known",
                estimate: "≈ \(Overture.buildings.count) footprints", downloadKB: 212,
                columns: [("id", "VARCHAR"), ("class", "VARCHAR"), ("height", "DOUBLE"), ("num_floors", "INTEGER"),
                          ("sources", "STRUCT[]"), ("geometry", "GEOMETRY (Polygon)")],
                sample: [["08b1e…4a0", "house", "7.5", "2"], ["08b1e…4a3", "hut", "—", "1"], ["08b1e…4b9", "farm_auxiliary", "—", "—"], ["08b1e…4c2", "house", "6.0", "2"]],
                location: "\(Overture.bucket)/theme=buildings/type=building/*.parquet", layer: .overtureBuildings,
                summary: "Building footprints conflated from OpenStreetMap and other sources."),
        Dataset(id: "overture.transportation", collection: .transportation, title: "Transportation Segments", path: "theme=transportation / type=segment",
                provider: "Overture Maps Foundation", geometry: "Lines", symbol: "road.lanes",
                tint: Color(red: 0.85, green: 0.62, blue: 0.20),
                license: "ODbL 1.0", licenseStatus: .known, attribution: "© OpenStreetMap contributors, Overture Maps Foundation",
                coverage: "Global", detail: "Road, path and track centrelines with class and surface",
                estimate: "≈ \(Overture.segments.count) segments", downloadKB: 64,
                columns: [("id", "VARCHAR"), ("subtype", "VARCHAR"), ("class", "VARCHAR"), ("names.primary", "VARCHAR"),
                          ("road_surface", "STRUCT[]"), ("connectors", "STRUCT[]"), ("geometry", "GEOMETRY (LineString)")],
                sample: [["0871f…1c2", "road", "secondary", "Wren Valley Road"], ["0871f…1c9", "road", "residential", "—"], ["0871f…1d0", "road", "track", "Lake Track"], ["0871f…1d4", "road", "path", "—"]],
                location: "\(Overture.bucket)/theme=transportation/type=segment/*.parquet", layer: .overtureRoads,
                summary: "The transportation network as segments and connectors."),
        Dataset(id: "overture.water", collection: .base, title: "Water", path: "theme=base / type=water",
                provider: "Overture Maps Foundation", geometry: "Polygons & lines", symbol: "drop",
                tint: Color(red: 0.20, green: 0.50, blue: 0.75),
                license: "ODbL 1.0", licenseStatus: .known, attribution: "© OpenStreetMap contributors, Overture Maps Foundation",
                coverage: "Global", detail: "Lakes, rivers and streams",
                estimate: "≈ 6 features", downloadKB: 120,
                columns: [("id", "VARCHAR"), ("subtype", "VARCHAR"), ("class", "VARCHAR"), ("names.primary", "VARCHAR"), ("geometry", "GEOMETRY")],
                sample: [["0861a…77e", "lake", "lake", "Lake Wren"], ["0861a…781", "stream", "stream", "Larkspur Creek"]],
                location: "\(Overture.bucket)/theme=base/type=water/*.parquet", layer: nil,
                summary: "Physical water features. Your map already draws a lake and streams by hand."),
        Dataset(id: "overture.landcover", collection: .base, title: "Land Cover", path: "theme=base / type=land_cover",
                provider: "Overture Maps Foundation", geometry: "Polygons", symbol: "leaf",
                tint: Color(red: 0.30, green: 0.58, blue: 0.32),
                license: "Not in cached descriptor", licenseStatus: .check, attribution: "Unknown — check the release notes before publishing",
                coverage: "Global", detail: "Generalized cover classes; source resolution unknown here",
                estimate: "Unknown until metadata is fetched", downloadKB: 0,
                columns: [("id", "VARCHAR"), ("subtype", "VARCHAR"), ("cartography", "STRUCT"), ("geometry", "GEOMETRY (Polygon)")],
                sample: [],
                location: "\(Overture.bucket)/theme=base/type=land_cover/*.parquet", layer: nil,
                summary: "Land cover classes for backgrounds at smaller scales."),
        Dataset(id: "overture.divisions", collection: .divisions, title: "Division Areas", path: "theme=divisions / type=division_area",
                provider: "Overture Maps Foundation", geometry: "Polygons", symbol: "map",
                tint: Color(red: 0.55, green: 0.40, blue: 0.65),
                license: "ODbL 1.0", licenseStatus: .known, attribution: "© OpenStreetMap contributors, Overture Maps Foundation",
                coverage: "Global", detail: "Administrative areas; not a legal boundary source",
                estimate: "≈ 2 areas", downloadKB: 410,
                columns: [("id", "VARCHAR"), ("subtype", "VARCHAR"), ("names.primary", "VARCHAR"), ("country", "VARCHAR"), ("geometry", "GEOMETRY (MultiPolygon)")],
                sample: [["0851c…09a", "locality", "Wren", "—"]],
                location: "\(Overture.bucket)/theme=divisions/type=division_area/*.parquet", layer: nil,
                summary: "Countries, regions and localities."),
        Dataset(id: "overture.addresses", collection: .addresses, title: "Addresses", path: "theme=addresses / type=address",
                provider: "Overture Maps Foundation", geometry: "Points", symbol: "signpost.right",
                tint: Color(red: 0.45, green: 0.45, blue: 0.50),
                license: "Varies by source", licenseStatus: .varies, attribution: "Per-source attribution required",
                coverage: "Partial", detail: "Coverage for this area unknown",
                estimate: "Unknown", downloadKB: 0,
                columns: [("id", "VARCHAR"), ("number", "VARCHAR"), ("street", "VARCHAR"), ("postcode", "VARCHAR"), ("sources", "STRUCT[]"), ("geometry", "GEOMETRY (Point)")],
                sample: [],
                location: "\(Overture.bucket)/theme=addresses/type=address/*.parquet", layer: nil,
                summary: "Address points where open sources exist."),
        Dataset(id: "copernicus.glo30", collection: .elevation, title: "Copernicus DEM GLO-30", path: "Cloud-optimized GeoTIFF tiles",
                provider: "ESA · Copernicus", geometry: "Raster · 1 band", symbol: "mountain.2",
                tint: Color(red: 0.55, green: 0.45, blue: 0.35),
                license: "Copernicus DEM licence", licenseStatus: .known, attribution: "© DLR e.V. 2010–2014 and © Airbus Defence and Space GmbH 2014–2018, provided under COPERNICUS by the European Union and ESA",
                coverage: "Global", detail: "30 m — coarser than your 10 m DEM",
                estimate: "1 tile", downloadKB: 14_800,
                columns: [("band 1", "Float32 · metres · EGM2008")], sample: [],
                location: "s3://copernicus-dem-30m/", layer: nil,
                summary: "A global surface model. Your project already has a finer 10 m DEM."),
        Dataset(id: "naturalearth.10m", collection: .naturalEarth, title: "Natural Earth 1:10m Cultural", path: "ne_10m_admin_0_countries …",
                provider: "Natural Earth", geometry: "Polygons & lines", symbol: "globe.europe.africa",
                tint: Color(red: 0.35, green: 0.55, blue: 0.70),
                license: "Public domain", licenseStatus: .known, attribution: "Made with Natural Earth",
                coverage: "Global", detail: "1:10 000 000 — too coarse for 1:25 000 detail",
                estimate: "Whole dataset", downloadKB: 4_600,
                columns: [("NAME", "VARCHAR"), ("ADM0_A3", "VARCHAR"), ("geometry", "GEOMETRY")], sample: [],
                location: "naturalearthdata.com", layer: nil,
                summary: "Useful for a locator inset, not for the main map."),
    ]

    /// Descriptors ship with the app (cached), so search and detail work with no network.
    static let all: [Dataset] = base.map(enrich) + extras

    private static func enrich(_ source: Dataset) -> Dataset {
        var d = source
        if d.id.hasPrefix("overture.") { d.release = "\(Overture.release) (pinned)" }
        if d.id == "naturalearth.10m" { d.release = "v5.1.2 (pinned)"; d.sends = "HTTPS download of the pinned files" }
        if d.id == "copernicus.glo30" {
            d.release = "2021 release (pinned)"
            d.sends = "HTTPS byte-range requests for 1° tiles"
            d.elevation = ElevationFacts(surface: "Surface model (DSM): includes buildings and trees",
                                         vertical: "Metres · EGM2008 geoid",
                                         native: "30 m (1 arc-second)",
                                         delivered: "30 m · not resampled")
        }
        return d
    }

    private static let extras: [Dataset] = [
        Dataset(id: "aws.terrarium", collection: .elevation, title: "AWS Terrain Tiles", path: "Terrarium PNG tiles · z0–15",
                provider: "Mapzen / AWS Open Data", geometry: "Raster · 1 band", symbol: "square.grid.3x3.topleft.filled",
                tint: Color(red: 0.45, green: 0.50, blue: 0.40),
                license: "Mixed open sources · attribution required", licenseStatus: .known,
                attribution: "Terrain Tiles: Mapzen, with data from SRTM, GMTED, ETOPO1, NED and others; see the tile source list",
                coverage: "Global", detail: "Resolution varies by place and zoom",
                estimate: "64 tiles at z13", downloadKB: 3_900,
                columns: [("band 1", "Float32 · metres · decoded from Terrarium RGB")], sample: [],
                location: "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png", layer: nil,
                summary: "Global and keyless. Detail is delivered per zoom, not a native survey resolution.",
                release: "No fixed release (tiles can change)",
                elevation: ElevationFacts(surface: "Mixed: bare earth and surface models by region",
                                          vertical: "Metres · mixed datums by source",
                                          native: "Varies by source (3–90 m)",
                                          delivered: "≈ 19 m at z13 · resampled, not native"),
                sends: "HTTPS tile requests (one per tile)"),
        Dataset(id: "opentopography.srtmgl1", collection: .elevation, title: "OpenTopography · SRTM GL1", path: "Global DEM API",
                provider: "OpenTopography", geometry: "Raster · 1 band", symbol: "key.fill",
                tint: Color(red: 0.30, green: 0.42, blue: 0.62),
                license: "Per product · shown before Add", licenseStatus: .known,
                attribution: "SRTM GL1 via OpenTopography; cite the product DOI shown in the plan",
                coverage: "60°N–56°S", detail: "Requests count against your API quota",
                estimate: "1 request", downloadKB: 2_400,
                columns: [("band 1", "Int16 · metres · EGM96")], sample: [],
                location: "https://portal.opentopography.org/API/globaldem", layer: nil,
                summary: "Needs a free API key. The key is stored in your Keychain and never shown to the assistant.",
                release: "SRTM GL1 v3 (pinned)",
                elevation: ElevationFacts(surface: "Surface model (DSM)",
                                          vertical: "Metres · EGM96 geoid",
                                          native: "30 m (1 arc-second)",
                                          delivered: "30 m · not resampled"),
                credentialProfile: "OpenTopography",
                sends: "HTTPS request with your area and API key"),
        Dataset(id: "local.huts", collection: .local, title: "huts_2026.geojson", path: "Project Folder / data",
                provider: "This Mac", geometry: "Points", symbol: "doc",
                tint: Color(red: 0.45, green: 0.45, blue: 0.50),
                license: "Your file", licenseStatus: .known, attribution: "Your own data: add credit if it comes from someone else",
                coverage: "Larkspur Range", detail: "WGS 84 · 23 features",
                estimate: "23 features", downloadKB: 0,
                columns: [("name", "VARCHAR"), ("beds", "INTEGER"), ("geometry", "GEOMETRY (Point)")],
                sample: [["1", "Corvid Hut", "24"], ["2", "Wren Lake Shelter", "6"]],
                location: "~/Maps/Larkspur Range/data/huts_2026.geojson", layer: nil,
                summary: "A file in the project folder. Importing it is local: nothing is sent over the network.",
                release: "Modified Oct 12, 2026", isLocal: true, sends: "Nothing: local file"),
    ]

    static let suggested = ["overture.places", "overture.transportation", "overture.buildings", "copernicus.glo30"]

    static func dataset(_ id: String?) -> Dataset? { all.first { $0.id == id } }

    static func stages(for d: Dataset, area: AcquisitionArea = .mapExtent) -> [String] {
        ["Resolving release \(Overture.release)",
         "Reading GeoParquet footers · 4 files",
         "Downloading matching row groups",
         "Verifying schema, CRS and feature counts",
         "Clipping to \(area.title.lowercased()) · writing working copy",
         "Adding layer to the map"]
    }
}

enum AcquisitionArea: String, CaseIterable, Identifiable {
    case mapExtent, corridor, view
    var id: String { rawValue }
    var title: String {
        switch self {
        case .mapExtent: "Map Extent"
        case .corridor: "Route Corridor · 500 m"
        case .view: "Current View (Snapshot)"
        }
    }
    var detail: String {
        switch self {
        case .mapExtent: "6.4 × 4.8 km · UTM 32N"
        case .corridor: "Buffer of High Route artwork"
        case .view: "Captured now; later panning does not change it"
        }
    }
}

/// What the on-device model understood from a natural-language catalog query.
struct Interpretation {
    struct Token: Identifiable { let id = UUID(); let label: String; let value: String; let symbol: String }
    let tokens: [Token]
    let ranked: [String]
    let reasons: [String: String]
    let area: AcquisitionArea

    static func make(for query: String) -> Interpretation {
        let q = query.lowercased()
        func has(_ words: [String]) -> Bool { words.contains { q.contains($0) } }
        var ranked: [String] = []
        var reasons: [String: String] = [:]
        var categories: [String] = []
        if has(["hut", "shelter", "bivouac"]) { categories.append("alpine_hut") }
        if has(["view", "lookout", "scenic"]) { categories.append("scenic_viewpoint") }
        if has(["water", "spring", "drink"]) { categories.append("drinking_water") }
        if has(["camp"]) { categories.append("campground") }
        if has(["park", "bus", "access", "transit"]) { categories.append(contentsOf: ["parking", "bus_stop"]) }
        if has(["place", "poi", "point", "interest"]) || !categories.isEmpty {
            ranked.append("overture.places")
            let names = categories.isEmpty ? "points of interest" : categories.map { Overture.category($0).name.lowercased() }.joined(separator: ", ")
            reasons["overture.places"] = "Has \(names) as categories. \(Overture.places.count) features fall inside the map extent in the cached index."
        }
        if has(["road", "track", "path", "access", "street", "transport"]) {
            ranked.append("overture.transportation")
            reasons["overture.transportation"] = "Road and track centrelines for access to the trailhead and hamlet."
        }
        if has(["building", "footprint", "hamlet", "village", "house"]) {
            ranked.append("overture.buildings")
            reasons["overture.buildings"] = "Footprints for Wren Hamlet and the huts; small enough to draw at 1:25 000."
        }
        if has(["lake", "river", "stream"]) {
            ranked.append("overture.water")
            reasons["overture.water"] = "Named water features. Your map already has hand-drawn water; compare before replacing."
        }
        if has(["forest", "land cover", "vegetation", "landcover"]) {
            ranked.append("overture.landcover")
            reasons["overture.landcover"] = "Generalized land cover. License is not in the cached descriptor — check before publishing."
        }
        if has(["elevation", "dem", "terrain", "relief"]) {
            ranked.append("copernicus.glo30")
            reasons["copernicus.glo30"] = "Global 30 m surface model. Coarser than your 10 m DEM — useful only to fill gaps."
        }
        if has(["boundary", "border", "admin", "municipal"]) {
            ranked.append("overture.divisions")
            reasons["overture.divisions"] = "Administrative areas. Not a legal boundary source."
        }
        if ranked.isEmpty { ranked = Catalog.suggested }

        let area: AcquisitionArea = has(["along", "corridor", "near the route", "near the trail"]) ? .corridor : .mapExtent
        var tokens: [Token] = []
        let themes = ranked.compactMap { Catalog.dataset($0)?.title }
        tokens.append(Token(label: "Data", value: themes.prefix(2).joined(separator: ", ") + (themes.count > 2 ? " +\(themes.count - 2)" : ""), symbol: "square.stack.3d.up"))
        if !categories.isEmpty {
            tokens.append(Token(label: "Categories", value: categories.joined(separator: " · "), symbol: "tag"))
        }
        tokens.append(Token(label: "Area", value: area.title, symbol: area == .corridor ? "point.topleft.down.to.point.bottomright.curvepath" : "rectangle.dashed"))
        tokens.append(Token(label: "Release", value: "Latest · \(Overture.release)", symbol: "clock.arrow.circlepath"))
        return Interpretation(tokens: tokens, ranked: ranked, reasons: reasons, area: area)
    }
}

// MARK: - Catalog workspace

struct CatalogView: View {
    @Bindable var model: ConceptModel
    @FocusState private var searchFocused: Bool

    private var datasets: [Dataset] {
        if model.collection == .suggested {
            return (model.interpretation?.ranked ?? Catalog.suggested).compactMap(Catalog.dataset)
        }
        return Catalog.all.filter { $0.collection == model.collection }
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            HStack(spacing: 0) {
                results
                    .frame(width: 320)
                Divider()
                detail
                    .frame(minWidth: 360, idealWidth: 480, maxWidth: .infinity)
            }
        }
        .onAppear { searchFocused = model.interpretation == nil }
    }

    // MARK: Search

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "sparkle.magnifyingglass")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(.tint)
                TextField("Describe the data you need — “huts and springs along the route”", text: $model.catalogQuery)
                    .textFieldStyle(.plain)
                    .font(.system(size: 15))
                    .focused($searchFocused)
                    .onSubmit { model.searchCatalog() }
                if model.interpreting {
                    ProgressView().controlSize(.small)
                } else if !model.catalogQuery.isEmpty {
                    Button { model.catalogQuery = ""; model.interpretation = nil } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.plain).foregroundStyle(.tertiary)
                }
            }
            .padding(.horizontal, 16)
            .frame(height: 44)
            .glassEffect(.regular.interactive(), in: .capsule)

            ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                if let i = model.interpretation {
                    Text("Understood as").font(.caption).foregroundStyle(.secondary)
                    ForEach(i.tokens) { t in
                        HStack(spacing: 4) {
                            Image(systemName: t.symbol)
                            Text(t.label).foregroundStyle(.secondary)
                            Text(t.value).fontWeight(.medium)
                        }
                        .font(.caption)
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .background(.tint.opacity(0.10), in: .capsule)
                    }
                } else {
                    Image(systemName: "lock.shield").foregroundStyle(.secondary)
                    Text("Searches cached catalog descriptors on this Mac. Nothing is requested until you add data.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .transition(.opacity)
        }
        .padding(.horizontal, 20)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }

    // MARK: Results

    private var results: some View {
        List(selection: $model.selectedDataset) {
            Section(model.collection == .suggested && model.interpretation != nil ? "Best Matches" : model.collection.title) {
                ForEach(datasets) { d in
                    DatasetRow(dataset: d, reason: model.interpretation?.reasons[d.id],
                               imported: d.layer.map { model.state.imported.contains($0) } ?? false,
                               needsKey: d.credentialProfile.map { !model.connections.contains($0) } ?? false)
                        .tag(d.id)
                }
            }
        }
        .listStyle(.inset)
        .alternatingRowBackgrounds(.disabled)
    }

    // MARK: Detail

    @ViewBuilder private var detail: some View {
        if let d = Catalog.dataset(model.selectedDataset) {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    HStack(alignment: .top, spacing: 12) {
                        DatasetIcon(dataset: d, size: 44)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(d.title).font(.title2.weight(.semibold))
                            Text("\(d.provider) · \(d.path)").font(.callout).foregroundStyle(.secondary)
                        }
                        Spacer()
                    }

                    CatalogPreview(dataset: d, area: model.area, route: model.state.route, terrain: model.terrain)
                        .frame(height: 250)
                        .clipShape(.rect(cornerRadius: 12))
                        .overlay(alignment: .bottomLeading) {
                            Text(d.isLocal ? "Extent of the file" : "Preview from cached sample · not downloaded")
                                .font(.caption2.weight(.medium))
                                .padding(.horizontal, 8).padding(.vertical, 4)
                                .glassEffect(.regular, in: .capsule)
                                .padding(10)
                        }

                    if let reason = model.interpretation?.reasons[d.id] {
                        Label { Text(reason) } icon: { Image(systemName: "sparkles").foregroundStyle(.tint) }
                            .font(.callout)
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(.tint.opacity(0.08), in: .rect(cornerRadius: 10))
                    } else {
                        Text(d.summary).font(.callout).foregroundStyle(.secondary)
                    }

                    Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 8) {
                        GridRow { fact("Geometry", d.geometry); fact("Coverage", d.coverage) }
                        GridRow { fact(d.isLocal ? "Modified" : "Release", d.release); fact("Detail", d.detail) }
                        if let e = d.elevation {
                            GridRow { fact("Surface", e.surface); fact("Vertical", e.vertical) }
                            GridRow { fact("Native resolution", e.native); fact("Delivered", e.delivered) }
                        }
                        GridRow { fact("In your area", d.estimate); fact("Download", d.isLocal ? "None · local file" : d.downloadKB > 0 ? "≈ \(sizeText(d.downloadKB)) (estimate)" : "Unknown") }
                        GridRow {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("License").font(.caption).foregroundStyle(.secondary)
                                LicenseBadge(dataset: d)
                            }
                            fact("Checked", d.isLocal ? "Read from the file just now" : "Descriptor cached Oct 14, 2026")
                        }
                    }

                    GroupBox {
                        Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 5) {
                            ForEach(d.columns, id: \.0) { c in
                                GridRow {
                                    Text(c.0).font(.callout.monospaced())
                                    Text(c.1).font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(4)
                    } label: {
                        Label("Schema", systemImage: "tablecells")
                    }

                    if !d.sample.isEmpty {
                        GroupBox {
                            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 5) {
                                ForEach(Array(d.sample.enumerated()), id: \.offset) { _, row in
                                    GridRow {
                                        ForEach(Array(row.enumerated()), id: \.offset) { i, v in
                                            Text(v).font(i == 0 ? .caption.monospaced() : .callout)
                                                .foregroundStyle(i == 0 ? .secondary : .primary)
                                                .lineLimit(1)
                                        }
                                    }
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(4)
                        } label: {
                            Label(d.isLocal ? "Sample Rows · from the file" : "Sample Rows · shipped with the descriptor (\(d.release))",
                                  systemImage: "list.bullet.rectangle")
                        }
                    }

                    GroupBox {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(d.attribution).font(.callout).textSelection(.enabled)
                            Text(d.location).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                            Button("Copy Attribution") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(d.attribution, forType: .string)
                                model.flash("Attribution copied")
                            }
                            .controlSize(.small)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(4)
                    } label: {
                        Label("Attribution & Location", systemImage: "c.circle")
                    }
                }
                .padding(20)
            }
            .safeAreaInset(edge: .bottom) { actionBar(d) }
        } else {
            ContentUnavailableView("Choose a Dataset", systemImage: "books.vertical",
                                   description: Text("Describe what you need, or browse collections in the sidebar."))
        }
    }

    private func actionBar(_ d: Dataset) -> some View {
        let imported = d.layer.map { model.state.imported.contains($0) } ?? false
        return HStack(spacing: 12) {
            Picker("Area", selection: $model.area) {
                ForEach(AcquisitionArea.allCases) { Text($0.title).tag($0) }
            }
            .fixedSize()
            Toggle("Clip to area", isOn: $model.clipToArea)
            Spacer()
            if let profile = d.credentialProfile, !model.connections.contains(profile) {
                Text("Requires an API key").font(.caption).foregroundStyle(.secondary)
                Button {
                    model.connectFor = d.id
                } label: {
                    Label("Connect…", systemImage: "key")
                }
                .buttonStyle(.glassProminent)
                .controlSize(.large)
            } else {
                if d.layer == nil {
                    Text("Preview only in this concept").font(.caption).foregroundStyle(.secondary)
                }
                Button {
                    model.startFetch(d)
                } label: {
                    Label(imported ? "In Map" : "Add to Map", systemImage: imported ? "checkmark" : "plus")
                }
                .buttonStyle(.glassProminent)
                .controlSize(.large)
                .disabled(d.layer == nil || imported || model.fetch != nil || d.licenseStatus == .check)
                .keyboardShortcut(.return, modifiers: .command)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(.bar)
    }

    private func fact(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.callout)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

func sizeText(_ kb: Int) -> String {
    kb >= 1000 ? String(format: "%.1f MB", Double(kb) / 1000) : "\(kb) KB"
}

struct DatasetIcon: View {
    let dataset: Dataset
    var size: Double = 32

    var body: some View {
        Image(systemName: dataset.symbol)
            .font(.system(size: size * 0.48, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(dataset.tint.gradient, in: .rect(cornerRadius: size * 0.24))
    }
}

struct LicenseBadge: View {
    let dataset: Dataset
    var body: some View {
        let (icon, color): (String, Color) = switch dataset.licenseStatus {
        case .known: ("checkmark.seal.fill", .green)
        case .check: ("questionmark.diamond.fill", .orange)
        case .varies: ("exclamationmark.triangle.fill", .orange)
        }
        Label(dataset.license, systemImage: icon)
            .font(.caption.weight(.medium))
            .foregroundStyle(color)
    }
}

struct DatasetRow: View {
    let dataset: Dataset
    let reason: String?
    let imported: Bool
    var needsKey = false

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            DatasetIcon(dataset: dataset)
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text(dataset.title).font(.body.weight(.medium))
                    if imported {
                        Text("In map").font(.caption2.weight(.semibold))
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background(.green.opacity(0.18), in: .capsule)
                    }
                    if needsKey {
                        Label("Requires API key", systemImage: "key.fill")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.orange)
                            .padding(.horizontal, 5).padding(.vertical, 1)
                            .background(.orange.opacity(0.14), in: .capsule)
                    }
                }
                Text("\(dataset.provider) · \(dataset.geometry)").font(.caption).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    LicenseBadge(dataset: dataset)
                    Text(dataset.estimate).font(.caption).foregroundStyle(.secondary)
                }
                if let reason {
                    Label(reason, systemImage: "sparkles")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
            }
        }
        .padding(.vertical, 4)
    }
}

/// Coverage preview over the project's terrain, with the requested area outlined.
struct CatalogPreview: View {
    let dataset: Dataset
    let area: AcquisitionArea
    let route: RoutePath
    let terrain: Terrain

    var body: some View {
        Canvas { ctx, size in
            let aspect = Terrain.aspect
            var w = size.width, h = size.width / aspect
            if h > size.height { h = size.height; w = h * aspect }
            let frame = CGRect(x: (size.width - w) / 2, y: (size.height - h) / 2, width: w, height: h)
            let t = CGAffineTransform(translationX: frame.minX, y: frame.minY).scaledBy(x: frame.width, y: frame.height)
            let s = max(frame.width / 728, 0.85)
            let toView = { (p: CGPoint) in CGPoint(x: frame.minX + p.x * frame.width, y: frame.minY + p.y * frame.height) }

            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(nsColor: .underPageBackgroundColor)))
            ctx.drawLayer { m in
                m.clip(to: Path(frame))
                m.opacity = 0.75
                m.draw(Image(decorative: terrain.tint, scale: 1), in: frame)
                var sh = m
                sh.blendMode = .multiply
                sh.draw(Image(decorative: terrain.shade, scale: 1), in: frame)
            }
            ctx.drawLayer { m in
                m.clip(to: Path(frame))
                m.stroke(route.path().applying(t), with: .color(MapRenderer.ink.opacity(0.6)),
                         style: StrokeStyle(lineWidth: 1.5, dash: [4, 3]))
                switch dataset.id {
                case "overture.places":
                    OvertureRenderer.drawPlaces(&m, toView: toView, scale: s, style: .badge, labels: false, halo: false)
                case "overture.buildings":
                    OvertureRenderer.drawBuildings(&m, transform: t, scale: s)
                case "overture.transportation":
                    OvertureRenderer.drawRoads(&m, transform: t, scale: s)
                default:
                    m.fill(Path(frame), with: .color(dataset.tint.opacity(0.18)))
                }
                switch area {
                case .mapExtent:
                    m.stroke(Path(frame.insetBy(dx: 2, dy: 2)), with: .color(.accentColor), style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                case .corridor:
                    m.stroke(route.path().applying(t), with: .color(.accentColor.opacity(0.22)),
                             style: StrokeStyle(lineWidth: frame.width * 500 / Ground.width, lineCap: .round, lineJoin: .round))
                case .view:
                    m.stroke(Path(frame.insetBy(dx: frame.width * 0.18, dy: frame.height * 0.15)), with: .color(.accentColor),
                             style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                }
            }
        }
    }
}

// MARK: - Acquisition plan (inspector while the catalog is open)

struct PlanInspector: View {
    @Bindable var model: ConceptModel

    var body: some View {
        if let d = Catalog.dataset(model.selectedDataset) {
            Form {
                Section("Acquisition Plan") {
                    LabeledContent("Source", value: d.title)
                    LabeledContent(d.isLocal ? "Modified" : "Release", value: d.release)
                    LabeledContent("Area", value: model.area.title)
                    Text(model.area.detail).font(.caption).foregroundStyle(.secondary)
                    LabeledContent("Result", value: model.clipToArea ? "Clipped, editable working copy" : "Intersecting features, editable copy")
                    LabeledContent("New layer", value: d.layer?.name ?? "—")
                }
                Section("Network") {
                    if d.isLocal {
                        LabeledContent("Destination", value: "This Mac")
                        LabeledContent("Sends", value: d.sends)
                        Label("Importing a local file makes no network request.", systemImage: "lock.shield")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        LabeledContent("Destination", value: d.location.hasPrefix("s3://overturemaps") ? "overturemaps-us-west-2 (AWS S3)" : d.location)
                        LabeledContent("Sends", value: d.sends)
                        if let profile = d.credentialProfile {
                            LabeledContent("Credentials", value: model.connections.contains(profile)
                                           ? "Profile “\(profile)” · key hidden" : "Requires API key · not connected")
                        } else {
                            LabeledContent("Credentials", value: "None · public source")
                        }
                        Label(d.credentialProfile == nil
                              ? "The files requested can reveal the approximate area. No project data or prompts are sent, and the on-device assistant is not involved."
                              : "The request includes your area and API key. The key comes from your Keychain; it never appears in the plan, logs or the assistant.",
                              systemImage: "info.circle")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Section("Estimates") {
                    LabeledContent("Features", value: d.estimate)
                    LabeledContent("Download", value: d.isLocal ? "None · local file" : d.downloadKB > 0 ? "≈ \(sizeText(d.downloadKB))" : "Unknown")
                    LabeledContent("Project disk", value: d.downloadKB > 0 ? "≈ \(sizeText(d.downloadKB * 2))" : "Unknown")
                }
                Section("Usage") {
                    LicenseBadge(dataset: d)
                    LabeledContent("Attribution", value: d.licenseStatus == .known ? "Required on the map" : "Unresolved")
                    if d.licenseStatus == .check {
                        Label("Add to Map is unavailable until the license is confirmed from the release notes.", systemImage: "exclamationmark.triangle")
                            .font(.caption).foregroundStyle(.orange)
                    }
                }
            }
            .formStyle(.grouped)
        } else {
            ContentUnavailableView("No Dataset", systemImage: "books.vertical")
        }
    }
}

// MARK: - Fetch progress

struct FetchCard: View {
    @Bindable var model: ConceptModel

    var body: some View {
        if let f = model.fetch {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.down.circle.fill").foregroundStyle(.tint)
                    Text("Adding \(f.dataset.title)").font(.subheadline.weight(.semibold))
                    Spacer()
                    Text("Network").font(.caption2.weight(.semibold))
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(.orange.opacity(0.18), in: .capsule)
                }
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(f.stages.enumerated()), id: \.offset) { i, stage in
                        HStack(spacing: 8) {
                            Group {
                                if i < f.stage { Image(systemName: "checkmark.circle.fill").foregroundStyle(.green) }
                                else if i == f.stage { ProgressView().controlSize(.mini) }
                                else { Image(systemName: "circle").foregroundStyle(.tertiary) }
                            }
                            .frame(width: 14)
                            Text(stage).font(.callout)
                                .foregroundStyle(i <= f.stage ? .primary : .tertiary)
                        }
                        if i == 2 && f.stage == 2 {
                            ProgressView(value: f.fraction) {
                                Text("\(f.receivedKB) of ≈ \(f.dataset.downloadKB) KB").font(.caption).monospacedDigit()
                            }
                            .padding(.leading, 22)
                        }
                    }
                }
                HStack {
                    Text("Nothing is added to the map until every check passes.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Cancel") { model.cancelFetch() }
                }
            }
            .padding(16)
            .frame(width: 340)
            .glassEffect(.regular, in: .rect(cornerRadius: 22))
            .transition(.move(edge: .trailing).combined(with: .opacity))
        }
    }
}
