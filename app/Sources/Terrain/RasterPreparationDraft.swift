// Better Cartography — proprietary, see app/LICENSE.
import Foundation

struct PreparationInput: Codable, Hashable, Sendable {
    var layer: String
    var terrain_source: String?
}
struct PreparationCRS: Codable, Hashable, Sendable {
    var kind: String
    var code: UInt32?
    var definition: String?
    var text: String { code.map { "EPSG:\($0)" } ?? definition ?? "" }
    init(_ text: String) {
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = value.split(separator: ":")
        if parts.count == 2, parts[0].uppercased() == "EPSG", let code = UInt32(parts[1]) {
            kind = "epsg"; self.code = code
        } else { kind = "proj"; definition = value }
    }
}
struct PreparationExtent: Codable, Equatable, Sendable {
    let min_x, min_y, max_x, max_y: Double
}
struct PreparationSpec: Codable, Sendable {
    struct Grid: Codable, Sendable {
        let crs: PreparationCRS
        let origin, resolution: [Double]
        let extent: PreparationExtent
    }
    struct Missing: Codable, Sendable { let type: String; let value: Double? }
    let grid: Grid
    let bands: [UInt32]
    let meaning: String
    let resampling: String?
    let output_type: String
    let output_nodata: Missing
    let values: String
    let alpha: String
    let allow_rounding: Bool
    let polygon_wkt: String?
}
struct PreparationDraft: Equatable {
    var crs = "EPSG:32100"
    var origin = "", resolution = "", extent = ""
    var bands = "1", meaning = "continuous", sampling = ""
    var type = "float64", missing = "NaN", values = "preserve_raw", alpha = "separate"
    var allowRounding = false
    var polygon = ""
    private func fields(_ string: String) -> [Substring] {
        string.split { $0 == "," || $0.isWhitespace }
    }
    func spec() throws -> PreparationSpec {
        func numbers(_ text: String, _ count: Int, _ label: String) throws -> [Double] {
            let items = fields(text), parsed = items.compactMap { Double($0) }
            guard items.count == count, parsed.count == count, parsed.allSatisfy(\.isFinite) else {
                throw PreparationProblem("\(label) needs \(count) finite coordinates separated by commas.")
            }
            return parsed
        }
        let e = try numbers(extent, 4, "Extent")
        let input = fields(bands)
        let selected = input.compactMap { UInt32($0) }
        guard !selected.isEmpty, selected.count == input.count else { throw PreparationProblem("Choose source bands in output order, such as 3, 1.") }
        let none = missing.trimmingCharacters(in: .whitespacesAndNewlines)
        let sentinel: PreparationSpec.Missing
        if none.caseInsensitiveCompare("NaN") == .orderedSame {
            sentinel = .init(type: "nan", value: nil)
        } else if let number = Double(none), number.isFinite {
            sentinel = .init(type: "value", value: number)
        } else { throw PreparationProblem("Choose NaN or a finite missing-data value.") }
        guard !crs.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw PreparationProblem("Enter a target CRS.") }
        let wkt = polygon.trimmingCharacters(in: .whitespacesAndNewlines)
        return try PreparationSpec(grid: .init(crs: PreparationCRS(crs), origin: numbers(origin, 2, "Origin"),
            resolution: numbers(resolution, 2, "Cell size"), extent: .init(min_x: e[0], min_y: e[1], max_x: e[2], max_y: e[3])),
            bands: selected, meaning: meaning, resampling: sampling.isEmpty ? nil : sampling,
            output_type: type, output_nodata: sentinel, values: values, alpha: alpha,
            allow_rounding: allowRounding, polygon_wkt: wkt.isEmpty ? nil : wkt)
    }
    mutating func load(_ s: PreparationSpec) {
        crs = s.grid.crs.text; origin = Self.join(s.grid.origin); resolution = Self.join(s.grid.resolution)
        let e = s.grid.extent; extent = Self.join([e.min_x, e.min_y, e.max_x, e.max_y])
        bands = s.bands.map(String.init).joined(separator: ", "); meaning = s.meaning; sampling = s.resampling ?? ""
        type = s.output_type; missing = s.output_nodata.value.map { String($0) } ?? "NaN"
        values = s.values; alpha = s.alpha; allowRounding = s.allow_rounding; polygon = s.polygon_wkt ?? ""
    }
    static func join(_ values: [Double]) -> String { values.map { String($0) }.joined(separator: ", ") }
}
struct PreparationProblem: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}
