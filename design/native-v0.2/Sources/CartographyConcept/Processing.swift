import Charts
import SwiftUI

// MARK: - Recipes

enum Recipe: String, CaseIterable, Identifiable {
    case terrain, slope, viewshed, steepness, facilities, profile
    var id: String { rawValue }

    var title: String {
        switch self {
        case .terrain: "Build Terrain Surface"
        case .slope: "Slope Classes"
        case .viewshed: "Viewshed"
        case .steepness: "Steepness by Section"
        case .facilities: "Facilities near Route"
        case .profile: "Route Elevation Profile"
        }
    }

    var subtitle: String {
        switch self {
        case .terrain: "DEM → fill → relief → contours"
        case .slope: "DEM → slope → classify"
        case .viewshed: "Line of sight from a point"
        case .steepness: "Zonal statistics per section"
        case .facilities: "Buffer and count places"
        case .profile: "Elevation along a line"
        }
    }

    var symbol: String {
        switch self {
        case .terrain: "mountain.2.fill"
        case .slope: "angle"
        case .viewshed: "eye"
        case .steepness: "chart.bar.xaxis"
        case .facilities: "circle.dashed.inset.filled"
        case .profile: "chart.line.uptrend.xyaxis"
        }
    }

    var tint: Color {
        switch self {
        case .terrain: Color(red: 0.55, green: 0.42, blue: 0.30)
        case .slope: Color(red: 0.90, green: 0.45, blue: 0.15)
        case .viewshed: Color(red: 0.85, green: 0.65, blue: 0.10)
        case .steepness: Color(red: 0.80, green: 0.25, blue: 0.20)
        case .facilities: Color(red: 0.15, green: 0.50, blue: 0.70)
        case .profile: Color(red: 0.35, green: 0.45, blue: 0.70)
        }
    }

    var output: LayerID? {
        switch self {
        case .terrain: .reliefV2
        case .slope: .slopeClasses
        case .viewshed: .viewshed
        case .steepness: .steepness
        case .facilities: .facilityCounts
        case .profile: nil
        }
    }

    var usesRoute: Bool { [.steepness, .facilities, .profile].contains(self) }

    static let terrainGroup: [Recipe] = [.terrain, .slope, .viewshed]
    static let analysisGroup: [Recipe] = [.steepness, .facilities, .profile]
}

enum VoidFill: String, CaseIterable, Identifiable { case local = "Interpolate locally", glo30 = "Copernicus GLO-30"; var id: String { rawValue } }
enum Observer: String, CaseIterable, Identifiable {
    case hut = "Corvid Hut", summit = "Mount Larkspur", viewpoint = "Pass Viewpoint"
    var id: String { rawValue }
    var point: CGPoint {
        switch self {
        case .hut: Features.hut
        case .summit: Terrain.peaks[0].point
        case .viewpoint: CGPoint(x: 0.52, y: 0.355)
        }
    }
}
enum GeometrySource: String, CaseIterable, Identifiable { case source = "Source line", artwork = "Edited artwork"; var id: String { rawValue } }

struct ProcessingParams: Equatable {
    var voidFill = VoidFill.local
    var multidirectional = true
    var azimuth = 315.0
    var zFactor = 1.5
    var contourInterval = 50.0
    var t1 = 15.0, t2 = 30.0, t3 = 45.0
    var observer = Observer.hut
    var eyeHeight = 1.7
    var radius = 4000.0
    var geometry = GeometrySource.source
    var sectionLength = 1000.0
    var buffer = 500.0
}

struct Step: Identifiable {
    let id: Int
    let symbol: String
    let tint: Color
    let title: String
    let detail: String
    let explanation: String
    var missing = false
}

extension Recipe {
    func steps(_ p: ProcessingParams, placesAvailable: Bool) -> [Step] {
        let dem = Step(id: 0, symbol: "square.grid.3x3.square", tint: .brown, title: "Elevation",
                       detail: "larkspur_dem_10m.tif · 10 m · metres (EGM2008)",
                       explanation: "Pinned to the project's DEM revision. Vertical units and datum come from its metadata.")
        let crs = Step(id: 0, symbol: "globe", tint: .indigo, title: "Processing CRS",
                       detail: "WGS 84 / UTM 32N · metres",
                       explanation: "The data is already in UTM 32N and the extent is 6.4 km wide, well inside the zone. Distances and areas are planar metres.")
        let route = Step(id: 0, symbol: "point.topleft.down.to.point.bottomright.curvepath", tint: .teal, title: "Route",
                         detail: p.geometry == .source ? "trails.gpkg · fid 112 (source line)" : "High Route artwork (edited)",
                         explanation: p.geometry == .source
                            ? "The surveyed line. Your artwork is a cartographic representation and may be displaced."
                            : "Your edited artwork. Results describe the drawn line, not the surveyed trail.")
        var out: [Step]
        switch self {
        case .terrain:
            out = [dem,
                   Step(id: 0, symbol: "square.dashed.inset.filled", tint: .gray, title: "Fill Voids",
                        detail: p.voidFill == .local ? "3 small voids · inverse-distance" : "From Copernicus GLO-30 · 30 m",
                        explanation: "Three no-data patches below 0.2 ha. Filled values are flagged in the output mask."),
                   crs,
                   Step(id: 0, symbol: "sun.max", tint: .orange, title: "Shaded Relief",
                        detail: p.multidirectional ? String(format: "Multidirectional · z %.1f×", p.zFactor) : String(format: "%.0f° · z %.1f×", p.azimuth, p.zFactor),
                        explanation: "Multidirectional blends four light directions so ridges read on every aspect."),
                   Step(id: 0, symbol: "circle.dotted.circle", tint: .brown, title: "Contours",
                        detail: String(format: "%.0f m · index every %.0f m", p.contourInterval, p.contourInterval * 5),
                        explanation: "Contours are regenerated from the filled surface so they agree with the relief.")]
        case .slope:
            out = [dem, crs,
                   Step(id: 0, symbol: "angle", tint: .orange, title: "Slope",
                        detail: "Degrees · 3×3 central difference",
                        explanation: "Slope of the 30 m analysis grid in degrees from horizontal."),
                   Step(id: 0, symbol: "slider.horizontal.3", tint: .red, title: "Classify",
                        detail: String(format: "<%.0f° · %.0f–%.0f° · %.0f–%.0f° · ≥%.0f°", p.t1, p.t1, p.t2, p.t2, p.t3, p.t3),
                        explanation: "Class breaks are yours to change. The lowest class is left transparent on the map.")]
        case .viewshed:
            out = [dem,
                   Step(id: 0, symbol: "mappin.and.ellipse", tint: .yellow, title: "Observer",
                        detail: String(format: "%@ · eye %.1f m", p.observer.rawValue, p.eyeHeight),
                        explanation: "Eye height is added to the ground elevation at the observer.",
                        missing: p.observer == .viewpoint && !placesAvailable),
                   crs,
                   Step(id: 0, symbol: "eye", tint: .yellow, title: "Line of Sight",
                        detail: String(format: "Radius %.1f km · no earth curvature", p.radius / 1000),
                        explanation: "Curvature and refraction are ignored; at under 6 km the effect is below 3 m.")]
        case .steepness:
            out = [route, dem, crs,
                   Step(id: 0, symbol: "scissors", tint: .teal, title: "Split",
                        detail: String(format: "Every %.0f m · last section shorter", p.sectionLength),
                        explanation: "Sections keep the route's identity and their distance range."),
                   Step(id: 0, symbol: "angle", tint: .orange, title: "Slope", detail: "Degrees from the DEM",
                        explanation: "Terrain slope under the route, not the path's own gradient."),
                   Step(id: 0, symbol: "sum", tint: .purple, title: "Zonal Statistics",
                        detail: "Mean · max slope · elevation range in a 30 m corridor",
                        explanation: "Zones are cells within 30 m of each section; empty zones are reported, not dropped."),
                   Step(id: 0, symbol: "slider.horizontal.3", tint: .red, title: "Classify",
                        detail: String(format: "Easy <%.0f° · Moderate · Steep ≥%.0f° (by max)", p.t1, p.t2),
                        explanation: "Classes use the maximum slope so a short steep step is not averaged away.")]
        case .facilities:
            out = [route,
                   Step(id: 0, symbol: "mappin.and.ellipse", tint: .orange, title: "Places",
                        detail: placesAvailable ? "Points of Interest · \(Overture.places.count) (Overture)" : "Missing — not in this map",
                        explanation: "Overture Places imported from the catalog, pinned to release \(Overture.release).",
                        missing: !placesAvailable),
                   crs,
                   Step(id: 0, symbol: "scissors", tint: .teal, title: "Split",
                        detail: String(format: "Every %.0f m", p.sectionLength),
                        explanation: "One corridor per section; no dissolve across sections."),
                   Step(id: 0, symbol: "circle.circle", tint: .blue, title: "Buffer",
                        detail: String(format: "%.0f m · round caps · no dissolve", p.buffer),
                        explanation: "Planar buffer in UTM metres."),
                   Step(id: 0, symbol: "number", tint: .purple, title: "Count",
                        detail: "Places covered by each corridor · zero kept",
                        explanation: "“Covers” includes places on the boundary. A place near two sections counts in both.")]
        case .profile:
            out = [route, dem,
                   Step(id: 0, symbol: "ruler", tint: .teal, title: "Sample", detail: "Every 30 m along the line",
                        explanation: "Bilinear elevation at each sample."),
                   Step(id: 0, symbol: "chart.line.uptrend.xyaxis", tint: .blue, title: "Profile",
                        detail: "Distance · elevation · ascent and descent",
                        explanation: "Ascent sums positive changes over the 30 m samples.")]
        }
        return out.enumerated().map { i, s in
            Step(id: i, symbol: s.symbol, tint: s.tint, title: s.title, detail: s.detail, explanation: s.explanation, missing: s.missing)
        }
    }

    static func interpret(_ goal: String) -> (Recipe, (inout ProcessingParams) -> Void) {
        let g = goal.lowercased()
        func has(_ w: [String]) -> Bool { w.contains { g.contains($0) } }
        var tweak: (inout ProcessingParams) -> Void = { _ in }
        let metres = g.range(of: #"(\d{2,4})\s?m\b"#, options: .regularExpression).flatMap { Double(g[$0].filter(\.isNumber)) }
        if has(["terrain", "relief", "hillshade", "shaded"]) {
            let strong = has(["dramatic", "strong", "bold"])
            return (.terrain, { p in if strong { p.zFactor = 2.2 } })
        }
        if has(["see", "visible", "view", "line of sight"]) {
            let obs: Observer = has(["summit", "larkspur", "peak"]) ? .summit : has(["viewpoint", "pass"]) ? .viewpoint : .hut
            return (.viewshed, { p in p.observer = obs })
        }
        if has(["facilit", "count", "within", "buffer", "near the route", "water", "huts near"]) {
            if let m = metres { tweak = { p in p.buffer = min(max(m, 100), 1000) } }
            return (.facilities, tweak)
        }
        if has(["profile", "ascent", "climb", "elevation along"]) { return (.profile, tweak) }
        if has(["avalanche", "slope class", "slope map", "steep terrain", "classes"]) { return (.slope, tweak) }
        if let m = metres, has(["section", "every"]) { tweak = { p in p.sectionLength = m } }
        return (.steepness, tweak)
    }
}

// MARK: - Results

struct Tile: Identifiable { let id = UUID(); let title: String; let value: String; let detail: String }
struct Bar: Identifiable { let id = UUID(); let label: String; let value: Double; let secondary: Double?; let color: Color }
struct RouteSegment { let points: [CGPoint]; let color: Color }

struct ProcessingResult {
    let recipe: Recipe
    let params: ProcessingParams
    let route: RoutePath
    var tiles: [Tile] = []
    var columns: [String] = []
    var rows: [[String]] = []
    var bars: [Bar] = []
    var barUnit = ""
    var rules: [Double] = []
    var profile: [Analysis.ProfilePoint] = []
    var overlay: CGImage?
    var relief: CGImage?
    var segments: [RouteSegment] = []
    var summary = ""
    var computedAt = Date()
}

enum Processor {
    static func routeLine(_ p: ProcessingParams, _ route: RoutePath) -> [CGPoint] {
        p.geometry == .source ? SourceLine.points : route.samples(per: 24)
    }

    static func run(_ recipe: Recipe, _ p: ProcessingParams, route: RoutePath) -> ProcessingResult {
        var r = ProcessingResult(recipe: recipe, params: p, route: route)
        func km(_ m: Double) -> String { String(format: "%.1f km", m / 1000) }
        switch recipe {
        case .terrain:
            r.relief = Analysis.relief(azimuth: p.azimuth, zFactor: p.zFactor, multidirectional: p.multidirectional)
            let elev = Analysis.grid
            let lo = elev.min() ?? 0, hi = elev.max() ?? 0
            let bins = 10
            var counts = [Int](repeating: 0, count: bins)
            for e in elev { counts[min(bins - 1, Int((e - lo) / (hi - lo) * Double(bins)))] += 1 }
            r.bars = counts.enumerated().map { i, c in
                let from = lo + Double(i) * (hi - lo) / Double(bins)
                return Bar(label: String(format: "%.0f", from), value: Double(c) / Double(elev.count) * 100, secondary: nil,
                           color: Color(hue: 0.28 - Double(i) * 0.025, saturation: 0.35, brightness: 0.55 + Double(i) * 0.04))
            }
            r.barUnit = "% of area"
            r.tiles = [Tile(title: "Elevation range", value: String(format: "%.0f–%.0f m", lo, hi), detail: "Filled surface"),
                       Tile(title: "Voids filled", value: "3", detail: "0.4 ha total · flagged"),
                       Tile(title: "Contours", value: String(format: "%.0f m", p.contourInterval), detail: String(format: "%d levels", Int((hi - lo) / p.contourInterval)))]
            r.summary = String(format: "Built a %@ relief with %.1f× exaggeration over %.0f–%.0f m. Three small voids were interpolated and are flagged in the mask.",
                               p.multidirectional ? "multidirectional" : String(format: "%.0f°", p.azimuth), p.zFactor, lo, hi)
        case .slope:
            let (img, shares) = Analysis.slopeClasses(p.t1, p.t2, p.t3)
            r.overlay = img
            let names = [String(format: "<%.0f°", p.t1), String(format: "%.0f–%.0f°", p.t1, p.t2), String(format: "%.0f–%.0f°", p.t2, p.t3), String(format: "≥%.0f°", p.t3)]
            r.bars = shares.enumerated().map { Bar(label: names[$0], value: $1 * 100, secondary: nil, color: SlopeClass.color($0)) }
            r.barUnit = "% of map area"
            r.columns = ["Class", "Share", "Area"]
            r.rows = shares.enumerated().map { [names[$0], String(format: "%.1f %%", $1 * 100), String(format: "%.2f km²", $1 * Ground.width * Ground.height / 1e6)] }
            let maxSlope = Analysis.slope.max() ?? 0
            r.tiles = [Tile(title: "Steepest cell", value: String(format: "%.0f°", maxSlope), detail: "30 m grid"),
                       Tile(title: String(format: "≥ %.0f°", p.t2), value: String(format: "%.0f %%", (shares[2] + shares[3]) * 100), detail: "of the map"),
                       Tile(title: "Mean slope", value: String(format: "%.0f°", Analysis.slope.reduce(0, +) / Double(Analysis.slope.count)), detail: "")]
            r.summary = String(format: "%.0f%% of the map is at or above %.0f°, concentrated on the north faces of Mount Larkspur and Corvid Peak. The steepest cell is %.0f°.",
                               (shares[2] + shares[3]) * 100, p.t2, maxSlope)
        case .viewshed:
            let (img, share) = Analysis.viewshed(from: p.observer.point, eyeHeight: p.eyeHeight, radius: p.radius)
            r.overlay = img
            let visiblePeaks = Terrain.peaks.filter { peak in
                let d = Ground.metres(p.observer.point, peak.point)
                guard d <= p.radius, d > 50 else { return d <= 50 }
                let eye = Analysis.elevation(p.observer.point) + p.eyeHeight
                let target = (Analysis.elevation(peak.point) - eye) / d
                return (1..<40).allSatisfy { k in
                    let t = Double(k) / 40
                    let q = CGPoint(x: p.observer.point.x + (peak.point.x - p.observer.point.x) * t,
                                    y: p.observer.point.y + (peak.point.y - p.observer.point.y) * t)
                    return (Analysis.elevation(q) - eye) / (d * t) <= target
                }
            }
            r.tiles = [Tile(title: "Visible", value: String(format: "%.0f %%", share * 100), detail: String(format: "within %.1f km", p.radius / 1000)),
                       Tile(title: "Observer", value: String(format: "%.0f m", Analysis.elevation(p.observer.point)), detail: p.observer.rawValue),
                       Tile(title: "Named peaks seen", value: "\(visiblePeaks.count) of \(Terrain.peaks.count)", detail: visiblePeaks.map(\.name).joined(separator: ", "))]
            r.columns = ["Peak", "Distance", "Visible"]
            r.rows = Terrain.peaks.map { pk in [pk.name, km(Ground.metres(p.observer.point, pk.point)), visiblePeaks.contains { $0.name == pk.name } ? "Yes" : "No"] }
            r.summary = String(format: "From %@ about %.0f%% of the ground within %.1f km is visible. %@",
                               p.observer.rawValue, share * 100, p.radius / 1000,
                               visiblePeaks.isEmpty ? "No named summits are in direct line of sight." : "In sight: " + visiblePeaks.map(\.name).joined(separator: ", ") + ".")
        case .steepness, .facilities, .profile:
            let prof = Analysis.profile(routeLine(p, route))
            r.profile = prof
            let total = prof.last?.distance ?? 0
            let ascent = zip(prof, prof.dropFirst()).reduce(0) { $0 + max(0, $1.1.elevation - $1.0.elevation) }
            let descent = zip(prof, prof.dropFirst()).reduce(0) { $0 + max(0, $1.0.elevation - $1.1.elevation) }
            let high = prof.max { $0.elevation < $1.elevation }
            let sections = Analysis.sections(prof, length: recipe == .profile ? 1000 : p.sectionLength)
            switch recipe {
            case .steepness:
                func cls(_ s: Analysis.Section) -> Int { s.maxSlope >= p.t2 ? 2 : s.maxSlope >= p.t1 ? 1 : 0 }
                let colors = [Color(red: 0.30, green: 0.62, blue: 0.36), Color(red: 0.93, green: 0.62, blue: 0.15), Color(red: 0.80, green: 0.18, blue: 0.16)]
                let names = ["Easy", "Moderate", "Steep"]
                r.bars = sections.map { Bar(label: String(format: "%.0f", $0.from / 1000), value: $0.maxSlope, secondary: $0.meanSlope, color: colors[cls($0)]) }
                r.barUnit = "Slope (°) by km · bar max, dot mean"
                r.rules = [p.t1, p.t2]
                r.segments = sections.map { RouteSegment(points: $0.points, color: colors[cls($0)]) }
                r.columns = ["Section", "Mean", "Max", "Elevation", "Class"]
                r.rows = sections.map { [$0.label, String(format: "%.0f°", $0.meanSlope), String(format: "%.0f°", $0.maxSlope),
                                         String(format: "%.0f–%.0f m", $0.minElevation, $0.maxElevation), names[cls($0)]] }
                let steep = sections.filter { cls($0) == 2 }
                let worst = sections.max { $0.maxSlope < $1.maxSlope }
                r.tiles = [Tile(title: "Steep sections", value: "\(steep.count) of \(sections.count)", detail: String(format: "max ≥ %.0f°", p.t2)),
                           Tile(title: "Steepest", value: worst.map { String(format: "%.0f°", $0.maxSlope) } ?? "—", detail: worst?.label ?? ""),
                           Tile(title: "Ascent", value: String(format: "%.0f m", ascent), detail: km(total))]
                if let worst {
                    r.summary = String(format: "%d of %d sections are steep. The steepest is %@ (max %.0f°, mean %.0f°)%@. Total ascent %.0f m over %@.",
                                       steep.count, sections.count, worst.label, worst.maxSlope, worst.meanSlope,
                                       Ground.metres(worst.points.last ?? .zero, Features.hut) < 400 ? ", the climb to Corvid Hut" : "",
                                       ascent, km(total))
                }
            case .facilities:
                let places = Analysis.facilities(in: sections, places: Overture.places, distance: p.buffer)
                let colors = [Color(white: 0.55), Color(red: 0.20, green: 0.60, blue: 0.62), Color(red: 0.10, green: 0.35, blue: 0.70)]
                func cls(_ n: Int) -> Int { n == 0 ? 0 : n < 3 ? 1 : 2 }
                r.bars = zip(sections, places).map { s, ps in Bar(label: String(format: "%.0f", s.from / 1000), value: Double(ps.count), secondary: nil, color: colors[cls(ps.count)]) }
                r.barUnit = "Places within \(Int(p.buffer)) m, by km"
                r.segments = zip(sections, places).map { RouteSegment(points: $0.points, color: colors[cls($1.count)]) }
                r.columns = ["Section", "Places", "Categories"]
                r.rows = zip(sections, places).map { s, ps in
                    [s.label, "\(ps.count)", ps.isEmpty ? "—" : Set(ps.map { Overture.category($0.category).name }).sorted().joined(separator: ", ")]
                }
                let empty = places.filter(\.isEmpty).count
                let unique = Set(places.flatMap { $0.map(\.id) }).count
                r.tiles = [Tile(title: "Places reached", value: "\(unique) of \(Overture.places.count)", detail: "unique, within \(Int(p.buffer)) m"),
                           Tile(title: "Sections with none", value: "\(empty)", detail: "kept as zero"),
                           Tile(title: "Water sources", value: "\(Set(places.flatMap { $0.filter { $0.category == "drinking_water" }.map(\.id) }).count)", detail: "drinking water")]
                r.summary = "\(unique) of \(Overture.places.count) places are within \(Int(p.buffer)) m of the route. \(empty) section\(empty == 1 ? "" : "s") have none" +
                    (empty > 0 ? " — consider noting the gap in the map's legend." : ".") + " Counts are per section, so a place near two sections appears in both."
            default:
                r.columns = ["Km", "Elevation", "Slope"]
                r.rows = stride(from: 0, to: prof.count, by: max(1, prof.count / 12)).map { i in
                    [String(format: "%.1f", prof[i].distance / 1000), String(format: "%.0f m", prof[i].elevation), String(format: "%.0f°", prof[i].slope)]
                }
                r.tiles = [Tile(title: "Length", value: km(total), detail: p.geometry.rawValue),
                           Tile(title: "Ascent / descent", value: String(format: "+%.0f / −%.0f m", ascent, descent), detail: "30 m sampling"),
                           Tile(title: "High point", value: high.map { String(format: "%.0f m", $0.elevation) } ?? "—", detail: high.map { "at " + km($0.distance) } ?? "")]
                r.summary = String(format: "The route climbs %.0f m and descends %.0f m over %@. The high point, %.0f m, is at %@.",
                                   ascent, descent, km(total), high?.elevation ?? 0, km(high?.distance ?? 0))
            }
        }
        return r
    }
}

// MARK: - Model behaviour

extension ConceptModel {
    var placesAvailable: Bool { state.imported.contains(.overturePlaces) }
    var steps: [Step] { recipe.steps(params, placesAvailable: placesAvailable) }
    var isRunning: Bool { runStep != nil }
    var missingInput: Step? { steps.first(where: \.missing) }
    var canRun: Bool { !isRunning && missingInput == nil && params.voidFill == .local }

    var resultIsStale: Bool {
        guard let r = result else { return false }
        return r.recipe != recipe || r.params != params || (params.geometry == .artwork && r.route != state.route)
    }

    func openProcessing(goal: String? = nil) {
        withAnimation(.snappy) { workspace = .processing }
        if let goal { self.goal = goal; draft() }
    }

    func choose(_ r: Recipe) {
        guard !isRunning else { return }
        withAnimation(.snappy) {
            recipe = r
            draftedFrom = nil
            selectedStep = nil
            draftReveal = Int.max
        }
        refreshPreview()
    }

    func draft() {
        let g = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !g.isEmpty, !isRunning else { return }
        let (r, tweak) = Recipe.interpret(g)
        var p = ProcessingParams()
        tweak(&p)
        drafting = true
        recipe = r
        params = p
        draftReveal = 0
        draftedFrom = g
        selectedStep = nil
        refreshPreview()
        let count = r.steps(p, placesAvailable: placesAvailable).count
        Task {
            for k in 1...count {
                try? await Task.sleep(for: .milliseconds(260))
                withAnimation(.snappy) { self.draftReveal = k }
            }
            self.drafting = false
            self.draftReveal = Int.max
        }
    }

    func runRecipe() {
        guard canRun else { return }
        let r = recipe, p = params, route = state.route
        let n = steps.count
        withAnimation(.snappy) { runStep = 0 }
        runTask = Task {
            for k in 0..<n {
                withAnimation(.snappy) { self.runStep = k }
                try? await Task.sleep(for: .milliseconds(Int.random(in: 380...700)))
                guard !Task.isCancelled else { return }
            }
            let out = Processor.run(r, p, route: route)
            guard !Task.isCancelled else { return }
            withAnimation(.smooth) {
                self.result = out
                self.runStep = nil
            }
            self.runs.insert(RunRecord(recipe: r, date: .now, outcome: "Completed · \(n) steps"), at: 0)
        }
    }

    func stopRun() {
        guard let k = runStep else { return }
        runTask?.cancel()
        withAnimation(.snappy) { runStep = nil }
        runs.insert(RunRecord(recipe: recipe, date: .now, outcome: "Stopped at step \(k + 1)"), at: 0)
        flash("Stopped at step \(k + 1) — nothing was added; partial outputs were discarded")
    }

    func addResultToMap() {
        guard let r = result, !resultIsStale, let layer = r.recipe.output else { return }
        if state.imported.contains(layer) {
            flash("\(layer.name) is already in the map — remove it to add a new run")
            return
        }
        if let img = r.recipe == .terrain ? r.relief : r.overlay { derivedImages[layer] = img }
        if !r.segments.isEmpty { derivedSegments[layer] = r.segments }
        derivedRecipes[layer] = (r.recipe, r.params)
        edit("Add \(layer.name)") { $0.imported.append(layer) }
        history[history.count - 1] = HistoryEntry(actor: .processing, title: "Added \(layer.name)",
                                                  detail: "\(r.recipe.title) · computed on this Mac", date: .now)
        withAnimation(.smooth) {
            workspace = .map
            selection = layer
            tool = .select
        }
        flash("Added \(layer.name) with its recipe · ⌘Z to undo")
    }

    func refreshPreview() {
        guard recipe == .terrain else { return }
        reliefPreview = Analysis.relief(azimuth: params.azimuth, zFactor: params.zFactor,
                                        multidirectional: params.multidirectional, width: 210, height: 158)
    }
}

struct RunRecord: Identifiable {
    let id = UUID()
    let recipe: Recipe
    let date: Date
    let outcome: String
}

// MARK: - Workspace view

struct ProcessingView: View {
    @Bindable var model: ConceptModel

    private let suggestions = [
        "How steep is each km of the High Route?",
        "Build a print-quality terrain",
        "What can you see from Corvid Hut?",
        "Count places within 500 m of the route",
        "Elevation profile of the route",
        "Map slope classes for avalanche terrain",
    ]

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            HStack(spacing: 0) {
                RecipeColumn(model: model)
                    .frame(width: 340)
                Divider()
                ResultsColumn(model: model)
                    .frame(minWidth: 360, idealWidth: 480, maxWidth: .infinity)
            }
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "sparkles")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(.tint)
                    .symbolEffect(.pulse, isActive: model.drafting)
                TextField("Describe an analysis — “How steep is each km of the High Route?”", text: $model.goal)
                    .textFieldStyle(.plain)
                    .font(.system(size: 15))
                    .onSubmit { model.draft() }
                    .disabled(model.isRunning)
                if model.drafting { ProgressView().controlSize(.small) }
                Button { model.draft() } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.system(size: 22))
                }
                .buttonStyle(.plain)
                .foregroundStyle(model.goal.isEmpty ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.tint))
                .disabled(model.goal.isEmpty || model.isRunning)
            }
            .padding(.leading, 16).padding(.trailing, 10)
            .frame(height: 44)
            .glassEffect(.regular.interactive(), in: .capsule)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    if let g = model.draftedFrom {
                        Label("Drafted a \(model.steps.count)-step recipe from “\(g)”. Every step is editable.", systemImage: "sparkles")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        ForEach(suggestions, id: \.self) { s in
                            Button(s) { model.goal = s; model.draft() }
                                .buttonStyle(.glass)
                                .controlSize(.small)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }
}

struct RecipeColumn: View {
    @Bindable var model: ConceptModel

    var body: some View {
        let steps = model.steps
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 10) {
                    Image(systemName: model.recipe.symbol)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 32, height: 32)
                        .background(model.recipe.tint.gradient, in: .rect(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(model.recipe.title).font(.headline)
                        Text(model.draftedFrom != nil ? "Drafted by the assistant · editable" : "Recipe · \(steps.count) steps")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                .padding(.bottom, 14)

                ForEach(steps) { step in
                    if step.id < model.draftReveal {
                        StepCard(step: step, state: state(of: step.id), expanded: model.selectedStep == step.id) {
                            withAnimation(.snappy) { model.selectedStep = model.selectedStep == step.id ? nil : step.id }
                        }
                        .transition(.move(edge: .top).combined(with: .opacity))
                        if step.missing { missing(step) }
                        if step.id == 0 && model.recipe.usesRoute { geometryDecision }
                        if step.id == 1 && model.recipe == .terrain { voidDecision }
                        connector
                    }
                }
                if model.draftReveal >= steps.count { outputCard }
            }
            .padding(16)
            .animation(.snappy, value: model.draftReveal)
        }
        .safeAreaInset(edge: .bottom) { runBar }
    }

    private func state(of i: Int) -> StepCard.RunState {
        if let k = model.runStep { return i < k ? .done : i == k ? .running : .queued }
        if model.result != nil && !model.resultIsStale { return .done }
        return .idle
    }

    private var connector: some View {
        Image(systemName: "arrow.down")
            .font(.caption.weight(.bold))
            .foregroundStyle(.tertiary)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 4)
    }

    private func missing(_ step: Step) -> some View {
        Callout(symbol: "exclamationmark.triangle.fill", tint: .orange,
                text: step.title == "Observer" ? "Pass Viewpoint comes from Overture Places, which is not in this map." : "This recipe needs Points of Interest. Add Overture Places from the catalog first.") {
            Button("Find in Catalog") { model.openCatalog(query: "huts, viewpoints and water sources along the route") }
                .controlSize(.small)
        }
        .padding(.top, 6)
    }

    private var geometryDecision: some View {
        Callout(symbol: "questionmark.circle.fill", tint: .accentColor,
                text: String(format: "Analyse the surveyed source line or your edited artwork? The artwork is up to %.0f m from the source.", model.state.route.deviationMetres)) {
            Picker("", selection: $model.params.geometry) {
                ForEach(GeometrySource.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small)
        }
        .padding(.top, 6)
    }

    private var voidDecision: some View {
        Callout(symbol: "questionmark.circle.fill", tint: .accentColor,
                text: model.params.voidFill == .local
                    ? "Voids are small, so local interpolation is enough. GLO-30 would need a 14.8 MB download at coarser 30 m detail."
                    : "Filling from GLO-30 needs a network download; this concept does not fetch it. Choose local interpolation to run.") {
            Picker("", selection: $model.params.voidFill) {
                ForEach(VoidFill.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small)
        }
        .padding(.top, 6)
    }

    private var outputCard: some View {
        HStack(spacing: 10) {
            Image(systemName: model.recipe.output == nil ? "chart.xyaxis.line" : "square.3.layers.3d.top.filled")
                .foregroundStyle(.tint)
                .frame(width: 28, height: 28)
                .background(.tint.opacity(0.12), in: .rect(cornerRadius: 7))
            VStack(alignment: .leading, spacing: 2) {
                Text(model.recipe.output?.name ?? "Chart and table").font(.callout.weight(.semibold))
                Text(model.recipe.output == nil ? "Review only · export as CSV" : "Staged for review — not in the map until you add it")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.secondary, in: .rect(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.tint.opacity(0.35), style: StrokeStyle(lineWidth: 1, dash: [4, 3])))
    }

    private var runBar: some View {
        HStack(spacing: 10) {
            if let k = model.runStep {
                ProgressView(value: Double(k), total: Double(model.steps.count)).frame(width: 90)
                Text("Step \(k + 1) of \(model.steps.count)").font(.caption).monospacedDigit()
                Spacer()
                Button("Stop") { model.stopRun() }
            } else {
                Label("This Mac · no network", systemImage: "cpu")
                    .font(.caption).foregroundStyle(.secondary)
                    .lineLimit(1)
                    .help("Runs locally in about a second; inputs are pinned to their current revisions")
                Spacer(minLength: 4)
                if model.result != nil && !model.resultIsStale && model.recipe.output != nil {
                    Button { model.runRecipe() } label: { Image(systemName: "arrow.clockwise") }
                        .help("Run again")
                    Button {
                        model.addResultToMap()
                    } label: {
                        Label("Add to Map", systemImage: "plus")
                    }
                    .buttonStyle(.glassProminent)
                } else {
                    Button {
                        model.runRecipe()
                    } label: {
                        Label(model.result == nil ? "Run" : "Run Again", systemImage: "play.fill")
                    }
                    .buttonStyle(.glassProminent)
                    .disabled(!model.canRun)
                }
            }
        }
        .controlSize(.large)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(.bar)
    }
}

struct Callout<Accessory: View>: View {
    let symbol: String
    let tint: Color
    let text: String
    @ViewBuilder var accessory: Accessory

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: symbol).foregroundStyle(tint)
                Text(text).font(.caption).fixedSize(horizontal: false, vertical: true)
            }
            accessory
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.08), in: .rect(cornerRadius: 10))
        .padding(.leading, 18)
    }
}

struct StepCard: View {
    enum RunState { case idle, queued, running, done }
    let step: Step
    let state: RunState
    let expanded: Bool
    let tap: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: step.symbol)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 28, height: 28)
                    .background(step.tint.gradient, in: .rect(cornerRadius: 7))
                VStack(alignment: .leading, spacing: 2) {
                    Text(step.title).font(.callout.weight(.semibold))
                    Text(step.detail).font(.caption).foregroundStyle(step.missing ? .orange : .secondary)
                        .lineLimit(expanded ? nil : 1)
                }
                Spacer(minLength: 4)
                Group {
                    switch state {
                    case .idle: Image(systemName: "chevron.right").foregroundStyle(.tertiary).rotationEffect(.degrees(expanded ? 90 : 0))
                    case .queued: Image(systemName: "circle").foregroundStyle(.tertiary)
                    case .running: ProgressView().controlSize(.small)
                    case .done: Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                    }
                }
                .font(.caption)
            }
            if expanded {
                Text(step.explanation).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10)
        .background(.background.secondary, in: .rect(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(state == .running ? AnyShapeStyle(.tint) : AnyShapeStyle(.separator), lineWidth: state == .running ? 1.5 : 0.5))
        .contentShape(Rectangle())
        .onTapGesture(perform: tap)
    }
}

// MARK: - Results

struct ResultsColumn: View {
    @Bindable var model: ConceptModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let r = model.result, r.recipe == model.recipe {
                    if model.resultIsStale {
                        Callout(symbol: "exclamationmark.triangle.fill", tint: .orange,
                                text: "Parameters changed after this run. These results are out of date — run again before adding them to the map.") { EmptyView() }
                            .padding(.leading, -18)
                    }
                    tiles(r)
                    ResultMap(model: model, result: r)
                        .frame(height: 280)
                        .clipShape(.rect(cornerRadius: 12))
                    summary(r)
                    charts(r)
                    table(r)
                } else {
                    placeholder
                }
            }
            .padding(20)
            .opacity(model.isRunning ? 0.55 : 1)
        }
    }

    private var placeholder: some View {
        VStack(alignment: .leading, spacing: 14) {
            ResultMap(model: model, result: nil)
                .frame(height: 300)
                .clipShape(.rect(cornerRadius: 12))
                .overlay(alignment: .bottomLeading) {
                    Text(model.recipe == .terrain ? "Live preview · low resolution until you run" : "Inputs · results appear after the run")
                        .font(.caption2.weight(.medium))
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .glassEffect(.regular, in: .capsule)
                        .padding(10)
                }
            ContentUnavailableView {
                Label(model.isRunning ? "Running…" : "Ready to Run", systemImage: model.isRunning ? "gearshape.2" : "play.circle")
            } description: {
                Text("Review the recipe on the left, then Run (⌘R). Nothing changes in the map until you add the result.")
            }
        }
    }

    private func tiles(_ r: ProcessingResult) -> some View {
        HStack(spacing: 10) {
            ForEach(r.tiles) { t in
                VStack(alignment: .leading, spacing: 3) {
                    Text(t.title).font(.caption).foregroundStyle(.secondary)
                    Text(t.value).font(.title2.weight(.semibold)).monospacedDigit()
                        .lineLimit(1).minimumScaleFactor(0.6)
                    Text(t.detail).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(.background.secondary, in: .rect(cornerRadius: 12))
            }
        }
    }

    private func summary(_ r: ProcessingResult) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Label { Text(r.summary).fixedSize(horizontal: false, vertical: true) } icon: {
                Image(systemName: "sparkles").foregroundStyle(.tint)
            }
            .font(.callout)
            Text("Written from the computed table below · \(r.computedAt.formatted(date: .omitted, time: .shortened))")
                .font(.caption2).foregroundStyle(.secondary)
                .padding(.leading, 26)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.tint.opacity(0.08), in: .rect(cornerRadius: 10))
    }

    @ViewBuilder private func charts(_ r: ProcessingResult) -> some View {
        if !r.profile.isEmpty {
            GroupBox {
                Chart(r.profile) { p in
                    AreaMark(x: .value("Distance", p.distance / 1000), yStart: .value("Base", (r.profile.map(\.elevation).min() ?? 0) - 100), yEnd: .value("Elevation", p.elevation))
                        .foregroundStyle(.linearGradient(colors: [r.recipe.tint.opacity(0.35), r.recipe.tint.opacity(0.03)], startPoint: .top, endPoint: .bottom))
                        .interpolationMethod(.monotone)
                    LineMark(x: .value("Distance", p.distance / 1000), y: .value("Elevation", p.elevation))
                        .foregroundStyle(r.recipe.tint)
                        .interpolationMethod(.monotone)
                }
                .chartYScale(domain: ((r.profile.map(\.elevation).min() ?? 0) - 100)...((r.profile.map(\.elevation).max() ?? 1) + 100))
                .chartXAxisLabel("km")
                .chartYAxisLabel("m")
                .frame(height: 170)
            } label: {
                Label("Elevation Profile", systemImage: "chart.line.uptrend.xyaxis")
            }
        }
        if !r.bars.isEmpty {
            GroupBox {
                Chart {
                    ForEach(r.bars) { b in
                        BarMark(x: .value("Group", b.label), y: .value("Value", b.value))
                            .foregroundStyle(b.color)
                            .cornerRadius(3)
                        if let s = b.secondary {
                            PointMark(x: .value("Group", b.label), y: .value("Mean", s))
                                .foregroundStyle(.primary)
                                .symbolSize(28)
                        }
                    }
                    ForEach(r.rules, id: \.self) { v in
                        RuleMark(y: .value("Threshold", v))
                            .foregroundStyle(.secondary)
                            .lineStyle(StrokeStyle(lineWidth: 1, dash: [4, 3]))
                            .annotation(position: .top, alignment: .leading) {
                                Text(String(format: "%.0f°", v)).font(.caption2).foregroundStyle(.secondary)
                            }
                    }
                }
                .frame(height: 170)
            } label: {
                Label(r.barUnit, systemImage: "chart.bar.xaxis")
            }
        }
    }

    @ViewBuilder private func table(_ r: ProcessingResult) -> some View {
        if !r.rows.isEmpty {
            GroupBox {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 0) {
                    GridRow {
                        ForEach(r.columns, id: \.self) { Text($0).font(.caption.weight(.semibold)).foregroundStyle(.secondary) }
                    }
                    .padding(.vertical, 5)
                    Divider()
                    ForEach(Array(r.rows.enumerated()), id: \.offset) { i, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, v in
                                Text(v).font(.callout).monospacedDigit().lineLimit(1)
                            }
                        }
                        .padding(.vertical, 4)
                        .background(i % 2 == 1 ? AnyShapeStyle(.quaternary.opacity(0.4)) : AnyShapeStyle(.clear))
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(4)
                HStack {
                    Spacer()
                    Button("Copy as CSV") {
                        let csv = ([r.columns] + r.rows).map { $0.joined(separator: ",") }.joined(separator: "\n")
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(csv, forType: .string)
                        model.flash("Copied \(r.rows.count) rows as CSV")
                    }
                    .controlSize(.small)
                }
            } label: {
                Label("Table · \(r.rows.count) rows", systemImage: "tablecells")
            }
        }
    }
}

/// Map preview of inputs or results, drawn over the project terrain.
struct ResultMap: View {
    @Bindable var model: ConceptModel
    let result: ProcessingResult?

    var body: some View {
        let recipe = model.recipe
        let params = result?.params ?? model.params
        let relief = result?.relief ?? (recipe == .terrain ? model.reliefPreview : nil)
        let line = recipe.usesRoute ? Processor.routeLine(params, model.state.route) : []
        let showPlaces = recipe == .facilities && model.placesAvailable
        Canvas { ctx, size in
            let aspect = Terrain.aspect
            var w = size.width, h = size.width / aspect
            if h > size.height { h = size.height; w = h * aspect }
            let frame = CGRect(x: (size.width - w) / 2, y: (size.height - h) / 2, width: w, height: h)
            let t = CGAffineTransform(translationX: frame.minX, y: frame.minY).scaledBy(x: frame.width, y: frame.height)
            let toView = { (p: CGPoint) in CGPoint(x: frame.minX + p.x * frame.width, y: frame.minY + p.y * frame.height) }
            let s = max(frame.width / 728, 0.8)

            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(nsColor: .underPageBackgroundColor)))
            ctx.drawLayer { m in
                m.clip(to: Path(frame))
                m.draw(Image(decorative: model.terrain.tint, scale: 1), in: frame)
                var sh = m
                sh.blendMode = .multiply
                sh.draw(Image(decorative: relief ?? model.terrain.shade, scale: 1), in: frame)
                if recipe != .terrain {
                    m.stroke(model.terrain.majorContours.applying(t), with: .color(MapRenderer.contourInk.opacity(0.4)), lineWidth: 0.6)
                } else {
                    m.stroke(model.terrain.minorContours.applying(t), with: .color(MapRenderer.contourInk.opacity(0.35)), lineWidth: 0.4)
                    m.stroke(model.terrain.majorContours.applying(t), with: .color(MapRenderer.contourInk.opacity(0.6)), lineWidth: 0.9)
                }
                if let o = result?.overlay { m.draw(Image(decorative: o, scale: 1), in: frame) }

                if !line.isEmpty {
                    var p = Path(); p.addLines(line)
                    m.stroke(p.applying(t), with: .color(.white), style: StrokeStyle(lineWidth: 6, lineCap: .round, lineJoin: .round))
                    m.stroke(p.applying(t), with: .color(MapRenderer.ink.opacity(0.6)), style: StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round))
                    if recipe == .facilities && result == nil {
                        m.stroke(p.applying(t), with: .color(Color.blue.opacity(0.12)),
                                 style: StrokeStyle(lineWidth: frame.width * params.buffer * 2 / Ground.width, lineCap: .round, lineJoin: .round))
                    }
                }
                for seg in result?.segments ?? [] {
                    var p = Path(); p.addLines(seg.points)
                    m.stroke(p.applying(t), with: .color(seg.color), style: StrokeStyle(lineWidth: 5, lineCap: .round, lineJoin: .round))
                }
                if recipe == .facilities, result != nil {
                    var p = Path(); p.addLines(line)
                    m.stroke(p.applying(t), with: .color(Color.blue.opacity(0.10)),
                             style: StrokeStyle(lineWidth: frame.width * params.buffer * 2 / Ground.width, lineCap: .round, lineJoin: .round))
                }
                if showPlaces {
                    OvertureRenderer.drawPlaces(&m, toView: toView, scale: s, style: .badge, labels: false, halo: false)
                }
                if recipe == .viewshed {
                    let o = toView(params.observer.point)
                    let rx = frame.width * params.radius / Ground.width, ry = frame.height * params.radius / Ground.height
                    m.stroke(Path(ellipseIn: CGRect(x: o.x - rx, y: o.y - ry, width: rx * 2, height: ry * 2)),
                             with: .color(.yellow.opacity(0.7)), style: StrokeStyle(lineWidth: 1.2, dash: [5, 4]))
                    m.fill(Path(ellipseIn: CGRect(x: o.x - 6, y: o.y - 6, width: 12, height: 12)), with: .color(.yellow))
                    m.stroke(Path(ellipseIn: CGRect(x: o.x - 6, y: o.y - 6, width: 12, height: 12)), with: .color(.black), lineWidth: 1.2)
                }
                for peak in Terrain.peaks {
                    let c = toView(peak.point)
                    m.draw(Text(peak.name).font(.system(size: 9, weight: .semibold)).foregroundStyle(MapRenderer.ink.opacity(0.8)),
                           at: CGPoint(x: c.x, y: c.y + 10))
                }
            }
            ctx.stroke(Path(frame), with: .color(MapRenderer.ink.opacity(0.5)), lineWidth: 0.8)
        }
    }
}

// MARK: - Inspector

struct ProcessingInspector: View {
    @Bindable var model: ConceptModel

    var body: some View {
        Form {
            Section("Recipe") {
                LabeledContent("Operation", value: model.recipe.title)
                LabeledContent("Origin", value: model.draftedFrom != nil ? "Drafted by assistant" : "Chosen manually")
                LabeledContent("Steps", value: "\(model.steps.count)")
            }
            parameters
            Section("Environment") {
                LabeledContent("Runs", value: "On this Mac · CPU")
                LabeledContent("Network", value: "None")
                LabeledContent("Processing CRS", value: "EPSG:32632 · metres")
                LabeledContent("Analysis grid", value: String(format: "%.0f m cells", Analysis.cellX))
                LabeledContent("Inputs", value: "Pinned revisions")
            }
            Section("Output") {
                LabeledContent("Result", value: model.recipe.output?.name ?? "Chart and table only")
                Text("Results are staged. Adding them creates one undoable step that stores this recipe with the layer.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .disabled(model.isRunning)
        .onChange(of: model.params) { model.refreshPreview() }
    }

    @ViewBuilder private var parameters: some View {
        switch model.recipe {
        case .terrain:
            Section("Relief") {
                Picker("Void fill", selection: $model.params.voidFill) { ForEach(VoidFill.allCases) { Text($0.rawValue).tag($0) } }
                Toggle("Multidirectional", isOn: $model.params.multidirectional)
                slider("Azimuth", $model.params.azimuth, 0...360, "%.0f°").disabled(model.params.multidirectional)
                slider("Exaggeration", $model.params.zFactor, 1...3, "%.1f×")
                Picker("Contours", selection: $model.params.contourInterval) {
                    Text("25 m").tag(25.0); Text("50 m").tag(50.0); Text("100 m").tag(100.0)
                }
            }
        case .slope:
            Section("Class Breaks") {
                Stepper(value: $model.params.t1, in: 5...25, step: 5) { LabeledContent("Gentle below", value: String(format: "%.0f°", model.params.t1)) }
                Stepper(value: $model.params.t2, in: 20...40, step: 5) { LabeledContent("Steep from", value: String(format: "%.0f°", model.params.t2)) }
                Stepper(value: $model.params.t3, in: 35...60, step: 5) { LabeledContent("Very steep from", value: String(format: "%.0f°", model.params.t3)) }
            }
        case .viewshed:
            Section("Observer") {
                Picker("From", selection: $model.params.observer) { ForEach(Observer.allCases) { Text($0.rawValue).tag($0) } }
                Stepper(value: $model.params.eyeHeight, in: 0...20, step: 0.5) { LabeledContent("Eye height", value: String(format: "%.1f m", model.params.eyeHeight)) }
                slider("Radius", Binding(get: { model.params.radius / 1000 }, set: { model.params.radius = $0 * 1000 }), 1...6, "%.1f km")
            }
        case .steepness, .facilities, .profile:
            Section("Route") {
                Picker("Geometry", selection: $model.params.geometry) { ForEach(GeometrySource.allCases) { Text($0.rawValue).tag($0) } }
                if model.recipe != .profile {
                    Picker("Section length", selection: $model.params.sectionLength) {
                        Text("500 m").tag(500.0); Text("1 km").tag(1000.0); Text("2 km").tag(2000.0)
                    }
                }
            }
            if model.recipe == .steepness {
                Section("Classes") {
                    Stepper(value: $model.params.t1, in: 5...25, step: 5) { LabeledContent("Moderate from", value: String(format: "%.0f°", model.params.t1)) }
                    Stepper(value: $model.params.t2, in: 20...45, step: 5) { LabeledContent("Steep from", value: String(format: "%.0f°", model.params.t2)) }
                }
            }
            if model.recipe == .facilities {
                Section("Buffer") {
                    slider("Distance", $model.params.buffer, 100...1000, "%.0f m")
                    LabeledContent("Relationship", value: "Covers (boundary included)")
                    LabeledContent("Dissolve", value: "None")
                }
            }
        }
    }

    private func slider(_ title: String, _ value: Binding<Double>, _ range: ClosedRange<Double>, _ format: String) -> some View {
        LabeledContent(title) {
            HStack {
                Slider(value: value, in: range)
                Text(String(format: format, value.wrappedValue)).monospacedDigit().foregroundStyle(.secondary).frame(width: 52, alignment: .trailing)
            }
        }
    }
}
