// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The Layout workspace's page vocabulary (#841): the engine's page JSON
/// (`schemas/art.schema.json`, `Engine.page_*`), the paper presets and the
/// display units. Points are what the engine stores; millimetres, inches and
/// points are only how a value is shown and typed. Nothing here edits a
/// document: `LayoutWorkspaceModel` sends the patches composed here to the
/// engine, one undo step each.
enum LayoutUnits {
    /// Points per millimetre, as `carto_core::art::PT_PER_MM` computes it
    /// (`72.0 / 25.4`), so a preset or a typed length is the same `f64`.
    static let pointsPerMillimetre: Double = 72.0 / 25.4
    /// Points per inch (`carto_core::art::PT_PER_IN`).
    static let pointsPerInch: Double = 72.0
}

/// A unit a page length is shown and typed in. Lengths are stored in points.
enum LayoutLengthUnit: String, CaseIterable, Identifiable, Sendable {
    case millimetres = "mm", inches = "in", points = "pt"

    var id: String { rawValue }
    var symbol: String { rawValue }
    var title: String {
        switch self {
        case .millimetres: "Millimetres"
        case .inches: "Inches"
        case .points: "Points"
        }
    }
    /// Spoken after a value: "12 millimetres".
    var spokenName: String { title.lowercased() }

    var pointsPerUnit: Double {
        switch self {
        case .millimetres: LayoutUnits.pointsPerMillimetre
        case .inches: LayoutUnits.pointsPerInch
        case .points: 1
        }
    }

    /// `value` of this unit in points: `value * pointsPerUnit`, the
    /// multiplication `carto page --margins 12mm` does.
    func points(_ value: Double) -> Double { value * pointsPerUnit }

    /// `points` in this unit.
    func value(ofPoints points: Double) -> Double { points / pointsPerUnit }

    /// `points` as this unit's number, to 0.01 mm, 0.001 in or 0.01 pt,
    /// without trailing zeros: 34.0157… pt is "12" in millimetres.
    func format(_ points: Double) -> String {
        let digits = self == .inches ? 3 : 2
        let text = String(format: "%.\(digits)f", value(ofPoints: points))
        var trimmed = text
        if trimmed.contains(".") {
            while trimmed.hasSuffix("0") { trimmed.removeLast() }
            if trimmed.hasSuffix(".") { trimmed.removeLast() }
        }
        return trimmed == "-0" ? "0" : trimmed
    }

    /// `points` with this unit's symbol: "12 mm".
    func label(_ points: Double) -> String { "\(format(points)) \(symbol)" }

    /// A typed length in points: a number in this unit, or a number with its
    /// own `mm`, `in` or `pt` suffix (any case), as the CLI's `parse_length`
    /// reads it. `nil` for anything else or a value that is not finite. The
    /// engine decides whether the length is allowed.
    func parse(_ text: String) -> Double? {
        let lower = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        var number = Substring(lower)
        var unit = self
        for candidate in LayoutLengthUnit.allCases where lower.hasSuffix(candidate.symbol) {
            number = lower.dropLast(candidate.symbol.count)
            unit = candidate
            break
        }
        let digits = number.trimmingCharacters(in: .whitespaces)
        guard !digits.isEmpty, digits.allSatisfy({ $0.isNumber || $0 == "." || $0 == "-" || $0 == "+" }),
              let value = Double(digits), value.isFinite else { return nil }
        return unit.points(value)
    }
}

/// A named paper size: `carto_core::art::PageSize`, the presets `page.tree.add`
/// takes. ISO sizes in millimetres, US sizes in inches, converted exactly as
/// the engine converts them.
enum LayoutPagePreset: String, CaseIterable, Identifiable, Sendable {
    case a0 = "A0", a1 = "A1", a2 = "A2", a3 = "A3", a4 = "A4", a5 = "A5"
    case letter = "Letter", tabloid = "Tabloid", legal = "Legal"

    var id: String { rawValue }
    var name: String { rawValue }

    /// `[width, height]` in points: portrait (the shorter side first) unless
    /// `landscape`. Same operations, same order as `PageSize::size_pt`.
    func sizePt(landscape: Bool) -> [Double] {
        let mm = LayoutUnits.pointsPerMillimetre, inch = LayoutUnits.pointsPerInch
        let size: [Double] = switch self {
        case .a0: [841.0 * mm, 1189.0 * mm]
        case .a1: [594.0 * mm, 841.0 * mm]
        case .a2: [420.0 * mm, 594.0 * mm]
        case .a3: [297.0 * mm, 420.0 * mm]
        case .a4: [210.0 * mm, 297.0 * mm]
        case .a5: [148.0 * mm, 210.0 * mm]
        case .letter: [8.5 * inch, 11.0 * inch]
        case .tabloid: [11.0 * inch, 17.0 * inch]
        case .legal: [8.5 * inch, 14.0 * inch]
        }
        return landscape ? [size[1], size[0]] : size
    }

    /// The unit the preset is defined in, for its menu caption.
    var nativeUnit: LayoutLengthUnit {
        switch self {
        case .letter, .tabloid, .legal: .inches
        default: .millimetres
        }
    }

    /// "420 × 594 mm", "8.5 × 11 in".
    var caption: String {
        let size = sizePt(landscape: false)
        return "\(nativeUnit.format(size[0])) × \(nativeUnit.format(size[1])) \(nativeUnit.symbol)"
    }

    /// The preset a trim size is, either way round, within `tolerance`
    /// points (a hundredth of a millimetre by default); `nil` for a custom
    /// size.
    static func matching(_ sizePt: [Double], tolerance: Double = 0.03) -> LayoutPagePreset? {
        guard sizePt.count == 2 else { return nil }
        let short = min(sizePt[0], sizePt[1]), long = max(sizePt[0], sizePt[1])
        return allCases.first { preset in
            let size = preset.sizePt(landscape: false)
            return abs(size[0] - short) <= tolerance && abs(size[1] - long) <= tolerance
        }
    }
}

/// A page's orientation: landscape when it is wider than tall.
enum LayoutPageOrientation: String, CaseIterable, Identifiable, Sendable {
    case portrait = "Portrait", landscape = "Landscape"
    var id: String { rawValue }
    static func of(_ sizePt: [Double]) -> LayoutPageOrientation {
        sizePt.count == 2 && sizePt[0] > sizePt[1] ? .landscape : .portrait
    }
}

/// One ruler guide (`carto_core::art::Guide`).
struct LayoutGuide: Codable, Equatable, Sendable {
    enum Axis: String, Codable, Sendable { case horizontal, vertical }
    var axis: Axis
    var positionPt: Double
    enum CodingKeys: String, CodingKey { case axis, positionPt = "position_pt" }
}

/// One page as `Engine.page_list` reports it (`PageSummary`).
struct LayoutPageSummary: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let index: Int
    let name: String
    /// `[width, height]` of the trim box, in points.
    let sizePt: [Double]
    /// `[top, right, bottom, left]`, in points.
    let marginsPt: [Double]
    let bleedPt: Double
    let guides: [LayoutGuide]
    let itemCount: Int

    enum CodingKeys: String, CodingKey {
        case id, index, name, guides
        case sizePt = "size_pt", marginsPt = "margins_pt", bleedPt = "bleed_pt", itemCount = "item_count"
    }

    var width: Double { sizePt.first ?? 0 }
    var height: Double { sizePt.count > 1 ? sizePt[1] : 0 }
    var orientation: LayoutPageOrientation { .of(sizePt) }
    var preset: LayoutPagePreset? { .matching(sizePt) }
    func margin(_ side: LayoutMarginSide) -> Double {
        marginsPt.indices.contains(side.index) ? marginsPt[side.index] : 0
    }
    /// The one margin of every side, or `nil` when they differ.
    var uniformMargin: Double? {
        guard let first = marginsPt.first, marginsPt.count == 4,
              marginsPt.allSatisfy({ $0 == first }) else { return nil }
        return first
    }

    /// "A2 landscape", "Custom portrait".
    var sizeTitle: String { "\(preset?.name ?? "Custom") \(orientation.rawValue.lowercased())" }

    /// "594 × 420 mm".
    func dimensions(in unit: LayoutLengthUnit) -> String {
        "\(unit.format(width)) × \(unit.format(height)) \(unit.symbol)"
    }

    /// The list row's caption: "A2 landscape · 3 items".
    var listCaption: String {
        "\(sizeTitle) · \(itemCount) \(itemCount == 1 ? "item" : "items")"
    }

    /// The engine's page list, or why it could not be read: a list that
    /// fails to decode is reported, never shown as "No Pages".
    static func decodeList(_ json: String) -> (pages: [LayoutPageSummary], error: String?) {
        do {
            return (try JSONDecoder().decode([LayoutPageSummary].self, from: Data(json.utf8)), nil)
        } catch {
            return ([], "The document's pages could not be read (\(error.localizedDescription)). They are kept in the document; reopen it to try again.")
        }
    }
}

/// A side of the page whose margin a field edits.
enum LayoutMarginSide: Int, CaseIterable, Identifiable, Sendable {
    case top, right, bottom, left
    var id: Int { rawValue }
    /// Its position in `margins_pt`, `[top, right, bottom, left]`.
    var index: Int { rawValue }
    var title: String {
        switch self {
        case .top: "Top"
        case .right: "Right"
        case .bottom: "Bottom"
        case .left: "Left"
        }
    }
}

/// A new page (`PageSpec`).
struct LayoutPageSpec: Encodable, Equatable, Sendable {
    var name: String?
    var sizePt: [Double]
    var marginsPt: [Double]?
    var bleedPt: Double?
    enum CodingKeys: String, CodingKey {
        case name, sizePt = "size_pt", marginsPt = "margins_pt", bleedPt = "bleed_pt"
    }
    var jsonText: String {
        (try? String(decoding: JSONEncoder.sortedKeys.encode(self), as: UTF8.self)) ?? "{}"
    }
}

/// A change to a page's setup (`PagePatch`): only the fields it holds are
/// sent, so the engine leaves the others as they are.
struct LayoutPagePatch: Encodable, Equatable, Sendable {
    var name: String?
    var sizePt: [Double]?
    var marginsPt: [Double]?
    var bleedPt: Double?
    enum CodingKeys: String, CodingKey {
        case name, sizePt = "size_pt", marginsPt = "margins_pt", bleedPt = "bleed_pt"
    }
    var isEmpty: Bool { name == nil && sizePt == nil && marginsPt == nil && bleedPt == nil }
    var jsonText: String {
        (try? String(decoding: JSONEncoder.sortedKeys.encode(self), as: UTF8.self)) ?? "{}"
    }

    // MARK: Composition: the one patch each inspector control sends.

    /// The preset, keeping the page's orientation.
    static func size(_ preset: LayoutPagePreset, keeping page: LayoutPageSummary) -> LayoutPagePatch {
        LayoutPagePatch(sizePt: preset.sizePt(landscape: page.orientation == .landscape))
    }

    /// The trim size turned to `orientation`; `nil` when it already is (a
    /// square page is portrait and does not turn).
    static func orientation(_ orientation: LayoutPageOrientation, of page: LayoutPageSummary) -> LayoutPagePatch? {
        guard page.orientation != orientation, page.width != page.height else { return nil }
        return LayoutPagePatch(sizePt: [page.height, page.width])
    }

    /// The trim width, the height kept.
    static func width(_ points: Double, of page: LayoutPageSummary) -> LayoutPagePatch {
        LayoutPagePatch(sizePt: [points, page.height])
    }

    /// The trim height, the width kept.
    static func height(_ points: Double, of page: LayoutPageSummary) -> LayoutPagePatch {
        LayoutPagePatch(sizePt: [page.width, points])
    }

    /// Every margin set to `points`.
    static func margins(all points: Double) -> LayoutPagePatch {
        LayoutPagePatch(marginsPt: Array(repeating: points, count: 4))
    }

    /// One side's margin, the other three kept.
    static func margin(_ side: LayoutMarginSide, _ points: Double, of page: LayoutPageSummary) -> LayoutPagePatch {
        var margins = page.marginsPt.count == 4 ? page.marginsPt : [0, 0, 0, 0]
        margins[side.index] = points
        return LayoutPagePatch(marginsPt: margins)
    }

    static func bleed(_ points: Double) -> LayoutPagePatch { LayoutPagePatch(bleedPt: points) }

    static func rename(_ name: String) -> LayoutPagePatch { LayoutPagePatch(name: name) }
}

private extension JSONEncoder {
    static var sortedKeys: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }
}
