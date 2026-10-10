// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The projection picker's plain logic: the Custom tab's projections and the
/// PROJ strings they build, their defaults from the data, and the favourites
/// list. Foundation only, so the hostless test bundle compiles this file on
/// its own (`project.yml`).
enum CustomProjection: String, CaseIterable, Identifiable, Sendable {
    case laea, aea, lcc, ortho, robin, eqearth, eqc

    var id: String { rawValue }

    var title: String {
        switch self {
        case .laea: "Lambert azimuthal equal-area"
        case .aea: "Albers equal-area conic"
        case .lcc: "Lambert conformal conic"
        case .ortho: "Orthographic"
        case .robin: "Robinson"
        case .eqearth: "Equal Earth"
        case .eqc: "Plate carrée"
        }
    }

    /// Whether the projection takes a centre latitude (`+lat_0`).
    var usesCentreLatitude: Bool {
        switch self {
        case .laea, .aea, .lcc, .ortho: true
        case .robin, .eqearth, .eqc: false
        }
    }

    /// Whether it takes two standard parallels (`+lat_1`, `+lat_2`).
    var usesStandardParallels: Bool { self == .aea || self == .lcc }
}

/// Longitude and latitude bounds, in degrees.
struct GeoBounds: Hashable, Sendable {
    var west: Double
    var south: Double
    var east: Double
    var north: Double

    static let world = GeoBounds(west: -180, south: -90, east: 180, north: 90)

    var centreLongitude: Double { (west + east) / 2 }
    var centreLatitude: Double { (south + north) / 2 }
}

/// The Custom tab's fields, as typed: each is parsed when the PROJ string
/// is built, so a field never needs committing before Apply.
struct ProjectionParameters: Equatable, Sendable {
    var centreLatitude = "0"
    var centreLongitude = "0"
    var parallel1 = "20"
    var parallel2 = "50"
    var falseEasting = "0"
    var falseNorthing = "0"

    /// Centred on `bounds`, with standard parallels at one and five sixths
    /// of its latitudes (the engine's rule for Albers); 20° and 50° when
    /// those would be symmetric about the equator, which no conic takes.
    init(bounds: GeoBounds) {
        let span = bounds.north - bounds.south
        centreLatitude = Self.format(bounds.centreLatitude)
        centreLongitude = Self.format(bounds.centreLongitude)
        let p1 = Self.format(bounds.south + span / 6)
        let p2 = Self.format(bounds.south + span * 5 / 6)
        if let a = Double(p1), let b = Double(p2), a + b != 0 {
            parallel1 = p1
            parallel2 = p2
        }
    }

    init() {}

    /// The defaults for the data: the first Lambert azimuthal or Albers
    /// suggestion's parameters when the engine made one (`suggestions` are
    /// the suggested CRS strings, best first), else centred on `bounds`.
    static func defaults(suggestions: [String], bounds: GeoBounds?) -> ProjectionParameters {
        var params = ProjectionParameters(bounds: bounds ?? .world)
        if let laea = suggestions.lazy.map(parseProj).first(where: { $0["proj"] == "laea" }) {
            if let lat = laea["lat_0"] { params.centreLatitude = lat }
            if let lon = laea["lon_0"] { params.centreLongitude = lon }
        }
        if let aea = suggestions.lazy.map(parseProj).first(where: { $0["proj"] == "aea" }) {
            if let lat = aea["lat_0"] { params.centreLatitude = lat }
            if let lon = aea["lon_0"] { params.centreLongitude = lon }
            if let p1 = aea["lat_1"] { params.parallel1 = p1 }
            if let p2 = aea["lat_2"] { params.parallel2 = p2 }
        }
        return params
    }

    /// The PROJ string for `projection`, or why the fields don't make one.
    func projString(for projection: CustomProjection) -> Result<String, ParameterError> {
        func number(_ text: String, _ name: String, range: ClosedRange<Double>? = nil) throws(ParameterError) -> String {
            let trimmed = text.trimmingCharacters(in: .whitespaces)
            guard let value = Double(trimmed), value.isFinite else {
                throw ParameterError(message: "\(name) must be a number.")
            }
            if let range, !range.contains(value) {
                throw ParameterError(message: "\(name) must be from \(Self.format(range.lowerBound)) "
                    + "to \(Self.format(range.upperBound)).")
            }
            return Self.format(value)
        }
        do throws(ParameterError) {
            var parts = ["+proj=\(projection.rawValue)"]
            if projection.usesStandardParallels {
                let p1 = try number(parallel1, "Standard parallel 1", range: -90...90)
                let p2 = try number(parallel2, "Standard parallel 2", range: -90...90)
                if Double(p1) == -(Double(p2) ?? 0) {
                    throw ParameterError(message: "The standard parallels can’t be symmetric about the equator.")
                }
                parts += ["+lat_1=\(p1)", "+lat_2=\(p2)"]
            }
            if projection.usesCentreLatitude {
                parts.append("+lat_0=\(try number(centreLatitude, "Centre latitude", range: -90...90))")
            }
            parts.append("+lon_0=\(try number(centreLongitude, "Centre longitude", range: -180...180))")
            parts.append("+x_0=\(try number(falseEasting, "False easting"))")
            parts.append("+y_0=\(try number(falseNorthing, "False northing"))")
            parts += ["+datum=WGS84", "+units=m", "+no_defs"]
            return .success(parts.joined(separator: " "))
        } catch {
            return .failure(error)
        }
    }

    /// `+proj=laea +lat_0=46.8 +no_defs` → `["proj": "laea", "lat_0": "46.8",
    /// "no_defs": ""]`; empty for anything not a PROJ string.
    static func parseProj(_ text: String) -> [String: String] {
        guard text.trimmingCharacters(in: .whitespaces).hasPrefix("+") else { return [:] }
        var out: [String: String] = [:]
        for token in text.split(whereSeparator: \.isWhitespace) where token.hasPrefix("+") {
            let pair = token.dropFirst().split(separator: "=", maxSplits: 1)
            guard let key = pair.first else { continue }
            out[String(key)] = pair.count > 1 ? String(pair[1]) : ""
        }
        return out
    }

    /// At most two decimals, without trailing zeros: `46.80` → `46.8`,
    /// `-0.001` → `0`.
    static func format(_ value: Double) -> String {
        var text = String(format: "%.2f", value)
        while text.contains("."), text.hasSuffix("0") { text.removeLast() }
        if text.hasSuffix(".") { text.removeLast() }
        return text == "-0" ? "0" : text
    }
}

struct ParameterError: Error, Equatable, Sendable {
    let message: String
}

enum ProjectionGeometry {
    /// The longitude and latitude bounds of a view `extent` (min x, min y,
    /// max x, max y) in `crs`, for the CRSs whose inverse needs no PROJ:
    /// geographic WGS 84 and Web Mercator. `nil` for any other CRS.
    static func geoBounds(minX: Double, minY: Double, maxX: Double, maxY: Double, crs: String) -> GeoBounds? {
        let code = crs.uppercased().replacingOccurrences(of: " ", with: "")
        let raw: GeoBounds
        switch code {
        case "EPSG:4326", "OGC:CRS84", "WGS84":
            raw = GeoBounds(west: minX, south: minY, east: maxX, north: maxY)
        case "EPSG:3857", "EPSG:900913", "EPSG:3785":
            let radius = 6_378_137.0
            func lon(_ x: Double) -> Double { x / radius * 180 / .pi }
            func lat(_ y: Double) -> Double { (2 * atan(exp(y / radius)) - .pi / 2) * 180 / .pi }
            raw = GeoBounds(west: lon(minX), south: lat(minY), east: lon(maxX), north: lat(maxY))
        default:
            return nil
        }
        let bounds = GeoBounds(
            west: max(-180, min(180, raw.west)), south: max(-90, min(90, raw.south)),
            east: max(-180, min(180, raw.east)), north: max(-90, min(90, raw.north)))
        guard bounds.west < bounds.east, bounds.south < bounds.north else { return nil }
        return bounds
    }

    /// Whether `crs` names a catalog entry (`AUTHORITY:CODE`) rather than
    /// being a PROJ string or WKT.
    static func isAuthorityCode(_ crs: String) -> Bool {
        let parts = crs.split(separator: ":")
        return parts.count == 2 && parts[0].allSatisfy(\.isLetter) && !parts[1].isEmpty
            && parts[1].allSatisfy { $0.isNumber || $0.isLetter }
    }
}

/// The starred CRS strings, oldest first, as stored under the `UserDefaults`
/// key `projectionFavourites`.
struct ProjectionFavourites: Equatable, Sendable {
    static let defaultsKey = "projectionFavourites"

    private(set) var crs: [String]

    init(_ crs: [String] = []) {
        var seen = Set<String>()
        self.crs = crs.filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    func contains(_ value: String) -> Bool { crs.contains(value) }

    /// Star `value`, or unstar it when it is starred.
    mutating func toggle(_ value: String) {
        if let index = crs.firstIndex(of: value) {
            crs.remove(at: index)
        } else if !value.isEmpty {
            crs.append(value)
        }
    }

    static func load(from defaults: UserDefaults) -> ProjectionFavourites {
        ProjectionFavourites(defaults.stringArray(forKey: defaultsKey) ?? [])
    }

    func save(to defaults: UserDefaults) {
        defaults.set(crs, forKey: Self.defaultsKey)
    }
}

/// A row's place in the picker's list, which ↑/↓ walk through in order.
enum ProjectionListNavigation {
    /// The id after (`step` 1) or before (`step` -1) `current` in `ids`,
    /// stopping at the ends; the first (or last) when nothing is selected.
    static func move(from current: String?, by step: Int, in ids: [String]) -> String? {
        guard !ids.isEmpty else { return nil }
        guard let current, let index = ids.firstIndex(of: current) else {
            return step >= 0 ? ids.first : ids.last
        }
        return ids[max(0, min(ids.count - 1, index + step))]
    }
}
