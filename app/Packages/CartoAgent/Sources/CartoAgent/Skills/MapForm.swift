// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Evidence for an advisory map brief. Even a confirmed choice carries no
/// SQL, edit, classification or permission to act on the layer.
public enum MapForm: Sendable, Equatable {
    case ready(Source)
    case blocked(String)
    public static let skill = "map-form"

    public static func matches(_ goal: String) -> Bool {
        let text = SkillDiscovery.intent(goal)
        let question = #"(?:what|which) (?:(?:kind|type|form|style) of map|map (?:form|type|style)|(?:cartographic )?representation) (?:should|would|fits?|works?|is|could)\b"#
        return text.range(of: #"(?:^|[.!?] )"# + question, options: .regularExpression) != nil ||
            text.range(of: #"^(?:help me choose|recommend|suggest) (?:a |the )?(?:map type|map form|cartographic representation)\b"#,
                       options: .regularExpression) != nil
    }

    public enum Measure: String, Sendable, CaseIterable {
        case share = "Share of a total"
        case total = "Absolute amount"
        case density = "Density per km²"
        case category = "Categories"

        public var method: String {
            switch self {
            case .share, .density: "Choropleth"
            case .total: "Proportional circles"
            case .category: "Qualitative colors"
            }
        }
        var skill: String {
            switch self {
            case .share, .density: "thematic-fill"
            case .total: "proportional-symbols"
            case .category: "map-color"
            }
        }
    }

    /// Preserve an expressed preference. A conflicting measure requires
    /// separate consent in the brief before suggesting another treatment.
    public static func preference(_ goal: String) -> String? {
        let text = SkillDiscovery.intent(goal)
        let terms: [(String, [String])] = [
            ("Choropleth", ["choropleth", "shade the districts", "shaded regions"]),
            ("Proportional circles", ["circles", "proportional symbols"]),
            ("Qualitative colors", ["qualitative colors", "qualitative colours"]),
            ("Dot density", ["dot density"]), ("Heat map", ["heat map", "heatmap"])
        ]
        return terms.first { $0.1.contains(where: text.contains) }?.0
    }

    public struct Choice: Equatable, Sendable {
        public var measure: Measure?
        public var value: String
        public var denominator: String
        public var units: String
        public var changeDirection: Bool

        public init(measure: Measure? = nil, value: String = "", denominator: String = "",
                    units: String = "", changeDirection: Bool = false) {
            self.measure = measure
            self.value = value
            self.denominator = denominator
            self.units = units
            self.changeDirection = changeDirection
        }
    }

    public struct Recommendation: Equatable, Sendable {
        public let source: Source
        public let choice: Choice
        public let expression, reason, limitation, alternative, skillID: String
        fileprivate init(_ source: Source, _ choice: Choice, _ measure: Measure, _ expression: String,
                         _ reason: String, _ limitation: String, _ alternative: String) {
            self.source = source
            self.choice = choice
            self.expression = expression
            self.reason = reason
            self.limitation = limitation
            self.alternative = alternative
            skillID = measure.skill
        }
    }

    public struct Source: Equatable, Sendable {
        public let layerID, layerName, geometry: String
        public let revision: UInt64
        public let numeric, categories: [String]
        let hasStarter, hasQualitative: Bool

        public func review(_ choice: Choice, request: String) -> Result<Recommendation, MapWorkflowPlan.Stop> {
            guard let measure = choice.measure else {
                return .failure(.choice("What should readers compare across places?"))
            }
            let polygon = ["POLYGON", "MULTIPOLYGON"].contains(geometry)
            let point = ["POINT", "MULTIPOINT"].contains(geometry)
            if measure == .total && !point {
                return .failure(.choice("Which point layer locates the totals? Select it and check the map again. No centroids will be created."))
            }
            if (measure == .share || measure == .density) && !polygon {
                return .failure(.choice("Which polygon layer contains the areas and their values? Select it and check the map again."))
            }
            guard measure == .category ? hasQualitative : hasStarter else {
                return .failure(.choice("Check the available encodings and geometry in Styles before choosing this map form."))
            }
            guard (measure == .category ? categories : numeric).contains(choice.value) else {
                return .failure(.choice("Which field represents the measure? Supply a meaningful field, excluding identifiers."))
            }
            if measure == .share && (choice.value == choice.denominator || !numeric.contains(choice.denominator)) {
                return .failure(.choice("Which different field counts the full eligible population for the same time and area? Supply a denominator to compare shares."))
            }
            if let preference = MapForm.preference(request), preference != measure.method, !choice.changeDirection {
                return .failure(.choice("Keep \(preference) or switch to \(measure.method) for this comparison?"))
            }
            var confirmed = choice
            confirmed.units = choice.units.trimmingCharacters(in: .whitespacesAndNewlines)
            if measure == .category { confirmed.units = "categories" }
            if measure != .share { confirmed.denominator = "" }
            guard !confirmed.units.isEmpty, confirmed.units.count <= 48,
                  confirmed.units.rangeOfCharacter(from: .controlCharacters) == nil else {
                return .failure(.choice("What units do the values count? Supply up to 48 characters."))
            }
            let alternative = "To show totals, supply measured counts at actual point locations."
            switch measure {
            case .share:
                return .success(.init(self, confirmed, measure, "\(choice.value) ÷ \(choice.denominator) · share of \(confirmed.units)",
                    "Shade regions in order of share so areas with different totals are comparable.",
                    "Check small denominators and flag missing or zero totals. Shares hide the number affected.", alternative))
            case .density:
                return .success(.init(self, confirmed, measure, "\(choice.value) · \(confirmed.units) per km²",
                    "Shade polygons by concentration to account for different land areas.",
                    "Verify ground areas in km² and nonzero coverage. A regional mean hides local clusters.", alternative))
            case .total:
                return .success(.init(self, confirmed, measure, "\(choice.value) · \(confirmed.units)",
                    "Scale circle area to the total at each point. Include a size key.",
                    "Overlapping circles can conceal small values. Check zero, missing and negative values separately.",
                    "To compare shares, supply polygon boundaries and matched numerator and denominator counts."))
            case .category:
                return .success(.init(self, confirmed, measure, choice.value,
                    "Use distinct hues and redundant shapes or labels to distinguish unordered classes.",
                    "Too many categories are difficult to distinguish. Check the key without color.",
                    "An ordered ramp requires a measured quantity or a documented class order."))
            }
        }
    }

    /// Use exact names shared by the schema and thematic catalog. No field
    /// is auto-selected. The schema reports a sample geometry, so downstream
    /// classification must still verify geometry and per-row values.
    public static func inspect(layerID: String, revision: UInt64,
                               read: (String, JSONValue) throws -> JSONValue) throws -> Self {
        let selection = try read("host.selection.get", .object([:]))
        let tree = try read("layer.tree.list", .object([:]))
        guard selection["selected_layer_ids"] == .array([.string(layerID)]), selection["stale"] == .array([]),
              selection["revision"] == .integer(Int64(clamping: revision)),
              let layer = tree.arrayValue?.first(where: { $0["id"] == .string(layerID) }),
              layer["kind"] == .string("vector"), let name = layer["name"]?.stringValue else {
            return .blocked("Select one current vector layer, attach the selection and check the map again.")
        }
        let args = JSONValue.object(["layer_id": .string(layerID)])
        let schema = try read("data.layer.describe", args)
        let catalog = try read("style.thematic.list", args)
        guard let geometry = schema["geometry_type"]?.stringValue?.uppercased(),
              let columns = schema["columns"]?.arrayValue, let fields = catalog["fields"]?.arrayValue else {
            return .blocked("Check the layer geometry and available fields before comparing places.")
        }
        guard ["POINT", "MULTIPOINT", "POLYGON", "MULTIPOLYGON", "LINESTRING", "MULTILINESTRING"].contains(geometry) else {
            return .blocked("Check for mixed or unsupported geometry and choose a uniform layer.")
        }
        let types = Set(columns.compactMap { column -> [String]? in
            guard let name = column["name"]?.stringValue, let type = column["data_type"]?.stringValue else { return nil }
            return [name, type]
        })
        var numeric: [String] = []
        var categories: [String] = []
        for field in fields {
            guard let column = field["name"]?.stringValue, let type = field["data_type"]?.stringValue,
                  types.contains([column, type]), !column.isEmpty, column.count <= 128,
                  column.rangeOfCharacter(from: .controlCharacters) == nil else { continue }
            let key = column.lowercased().filter { $0.isLetter || $0.isNumber }
            if ["fid", "oid", "uuid", "gid", "pk", "year", "zip", "fips"].contains(key)
                || ["id", "identifier", "code", "key"].contains(where: key.hasSuffix) { continue }
            if type.range(of: #"^(?:U?(?:TINY|SMALL|BIG|HUGE)?INT(?:EGER)?|REAL|FLOAT|DOUBLE|DECIMAL(?:\(\d+,\s*\d+\))?)$"#,
                          options: .regularExpression) != nil {
                numeric.append(column)
            } else if ["VARCHAR", "BOOLEAN"].contains(type) { categories.append(column) }
        }
        let starter = geometry.hasSuffix("POLYGON") ? "polygon" : geometry.hasSuffix("POINT") ? "point" : ""
        let supported = catalog["starters"]?.arrayValue?.contains { $0["geometry"] == .string(starter) } == true
        let qualitative = catalog["palettes"]?.arrayValue?.contains { $0["kind"] == .string("qualitative") } == true
        return .ready(Source(layerID: layerID, layerName: name, geometry: geometry, revision: revision,
                             numeric: numeric, categories: categories, hasStarter: supported, hasQualitative: qualitative))
    }
}
