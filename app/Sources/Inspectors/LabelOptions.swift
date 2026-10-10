// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The label editor's plain logic: font weights and families, and the
/// lengths of a label's placement. Foundation only, so the hostless test
/// bundle compiles it on its own (see `project.yml`).
enum LabelOptions {
    // MARK: Font

    /// The CSS weights the weight picker offers, with their names.
    static let namedWeights: [(weight: UInt16, name: String)] = [
        (100, "Thin"), (200, "Extra Light"), (300, "Light"), (400, "Regular"),
        (500, "Medium"), (600, "Semibold"), (700, "Bold"), (800, "Extra Bold"),
        (900, "Black"),
    ]

    /// The picker's weights: 100…900 by hundreds, and the label's own when
    /// the style JSON set another (550), in order.
    static func weights(including current: UInt16) -> [UInt16] {
        var weights = namedWeights.map(\.weight)
        if !weights.contains(current) {
            weights.append(current)
            weights.sort()
        }
        return weights
    }

    /// "Semibold (600)"; a weight between the named ones is its number.
    static func weightName(_ weight: UInt16) -> String {
        guard let named = namedWeights.first(where: { $0.weight == weight }) else { return "\(weight)" }
        return "\(named.name) (\(weight))"
    }

    /// The family picker's families: the installed ones, de-duplicated and
    /// sorted as Finder sorts names, and the label's own when it is not
    /// installed here (a style from another Mac), so the picker can show it.
    static func fontFamilies(installed: [String], current: String?) -> [String] {
        var families = Array(Set(installed))
        if let current, !families.contains(current) { families.append(current) }
        return families.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    // MARK: Lengths

    /// Clamped to `range` and rounded to two decimals, so a stepper's 0.1
    /// steps write no float noise (0.30000000000000004) into the style.
    static func length(_ value: Double, in range: ClosedRange<Double>) -> Double {
        guard value.isFinite else { return range.lowerBound }
        let clamped = min(max(value, range.lowerBound), range.upperBound)
        return (clamped * 100).rounded() / 100
    }

    /// An optional length's field ("14"; empty for none).
    static func lengthText(_ value: Double?) -> String {
        guard let value else { return "" }
        return value.formatted(.number.grouping(.never).precision(.fractionLength(0...2))
            .locale(Locale(identifier: "en_US_POSIX")))
    }

    /// An optional length typed into a field: `.some(nil)` for an empty
    /// field, `.some(length)` for a non-negative number (a point or a comma
    /// as the decimal separator; clamped to `range`, two decimals), `nil`
    /// for anything else, which the field reverts.
    static func optionalLength(from text: String, in range: ClosedRange<Double>) -> Double?? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return .some(nil) }
        guard let value = Double(trimmed.replacingOccurrences(of: ",", with: ".")),
              value.isFinite, value >= 0
        else { return nil }
        return .some(length(value, in: range))
    }

    // MARK: Placement

    /// The placement picker's choices. `byGeometry` is no placement: next to
    /// points, along lines, inside polygons.
    enum PlacementKind: String, CaseIterable, Identifiable {
        case byGeometry, point, line, polygon

        var id: Self { self }

        var title: String {
            switch self {
            case .byGeometry: "By geometry"
            case .point: "Point"
            case .line: "Line"
            case .polygon: "Polygon"
            }
        }
    }

    /// The engine's defaults for a placement that leaves them out
    /// (`carto-core` `Placement`): the gap between marker and text, the
    /// leader width, and whether line labels stay upright.
    static let defaultOffset = 2.0
    static let defaultLeaderWidth = 0.75
    static let defaultUpright = true
    /// A halo switched on: 1 point wide (`LabelHalo::DEFAULT_WIDTH`).
    static let defaultHaloWidth = 1.0

    /// The ranges the length fields clamp to; the engine needs only that
    /// they are non-negative.
    static let offsetRange = 0.0...200
    static let leaderRange = 0.0...500
    static let leaderWidthRange = 0.0...20
    static let repeatRange = 0.0...10_000
    static let haloWidthRange = 0.0...50
}
