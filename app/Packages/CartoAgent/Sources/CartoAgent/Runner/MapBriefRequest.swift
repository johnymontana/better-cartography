// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The human part of a map brief. Layer names, labels, skill text and model
/// output are never arguments to these decisions. Empty fields are unknown.
public struct MapBriefRequest: Equatable, Sendable {
    public enum Measure: String, CaseIterable, Sendable {
        case totals = "Population totals"
        case density = "Population density"

        public static func answer(_ text: String) -> Self? {
            switch text.lowercased().trimmingCharacters(in: .whitespacesAndNewlines) {
            case "total", "totals", "population totals", "count", "counts": .totals
            case "density", "population density": .density
            default: nil
            }
        }
    }

    public let original: String
    public var purpose: String
    public var audience: String
    public var area: String
    public var medium: String
    public var orientation: String?
    public var constraints: String
    public var measure: Measure?
    public let concernsPopulation: Bool

    public var asksAboutForm: Bool { MapForm.matches(original) }

    public var question: String? {
        !asksAboutForm && concernsPopulation && measure == nil ? "Should the map show population totals or people per unit of area?" : nil
    }

    /// Route creation requests, leaving inspections, edits of the existing
    /// map, quoted names and explicit exports on the usual tool path. The
    /// composer also offers an explicit brief for less common phrasing.
    public static func recognizes(_ prompt: String) -> Bool {
        if MapForm.matches(prompt) { return true }
        let text = prompt.lowercased().trimmingCharacters(in: .whitespacesAndNewlines)
        let request = text.replacingOccurrences(
            of: #"^(?:please\s+|(?:can|could|would) you\s+)*"#, with: "", options: .regularExpression)
        let creation = #"^(?:make|create|plan|design|prepare|build|draw|produce|i want|i need)\s+(?:me\s+)?(?:an? )?"#
        let subject = #"(?:(?:a[0-6]|portrait|landscape|one[- ]page|printable|family|visitor|tourist|population|district|trail|hiking|walking|reference|thematic|density|rate|pdf) )*map\b"#
        return [
            #"^map (?:the |total )?population\b"#,
            creation + subject,
            #"^(?:(?:make|create|plan|design|prepare|build|produce|i want|i need) (?:me )?(?:an? )?)?(?:a[0-6] )?(?:visitor|hiking|trail|map[- ]only) (?:pdf|png|svg)\b"#,
            #"^(?:make|turn) (?:this|the [^".\n]+?) (?:into )?an? "# + subject,
            #"^(?:an? )?(?:a[0-6]|visitor|hiking|trail|population|district) "# + subject
        ].contains { request.range(of: $0, options: .regularExpression) != nil } && !RateMapRequest.recognizes(prompt)
    }

    public init(humanRequest: String) {
        original = humanRequest
        let words = Set(humanRequest.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init))
        func mentions(_ terms: Set<String>) -> Bool { !words.isDisjoint(with: terms) }
        concernsPopulation = words.contains("population")
        let density = mentions(["density", "densities"]) || humanRequest.lowercased().contains("people per ")
        let totals = mentions(["total", "totals", "counts", "count"])
        if concernsPopulation && totals != density { measure = density ? .density : .totals }
        if MapForm.matches(humanRequest) { purpose = "Choose a map form" }
        else if concernsPopulation { purpose = "Population map" }
        else if mentions(["visitor", "visitors", "tourist", "tourists"]) { purpose = "Visitor map" }
        else if mentions(["hike", "hiking", "hikers", "trails", "trail"]) { purpose = "Trail map" }
        else { purpose = "" }

        if mentions(["family", "families"]) { audience = "Families" }
        else if mentions(["hikers", "visitors", "students", "residents", "renters"]) {
            audience = ["hikers", "visitors", "students", "residents", "renters"].filter(words.contains).map(\.capitalized).joined(separator: ", ")
        } else { audience = "" }

        // Retain the spelling of named areas. A place mentioned here does
        // not become coordinates or a selected feature without a later read.
        area = ""
        if let match = humanRequest.range(of: #"\bmap (?:of|around|in) [^.,;!?\n]+"#, options: [.regularExpression, .caseInsensitive]) {
            let name = humanRequest[match].split(separator: " ").dropFirst(2)
                .prefix { !["for", "with", "using", "in", "on", "and"].contains($0.lowercased()) }
                .joined(separator: " ")
            if !name.isEmpty && name.caseInsensitiveCompare(audience) != .orderedSame && !name.lowercased().contains("population") { area = name }
        }
        if mentions(["portrait", "landscape"]) && !(words.contains("portrait") && words.contains("landscape")) {
            orientation = words.contains("landscape") ? "Landscape" : "Portrait"
        }
        medium = ["A0", "A1", "A2", "A3", "A4", "A5", "A6", "PDF", "PNG", "SVG", "print", "screen"]
            .filter { words.contains($0.lowercased()) }.joined(separator: " · ")
        constraints = humanRequest.components(separatedBy: CharacterSet(charactersIn: ".!?\n"))
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { line in ["keep ", "preserve ", "do not ", "don't ", "leave "].contains { line.lowercased().hasPrefix($0) } }
            .joined(separator: ". ")
    }
}
