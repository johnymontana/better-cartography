// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Compare two saved numeric classifications without fitting either one again.
/// Human source review and permission to change one style are separate steps.
enum MapComparison {
    typealias Block = MapCheck.Block
    typealias Session = MapCheck.Session
    typealias Result = MapCheck.Result
    static let verified = "Sources verified"
    static let keep = "Keep both maps"
    static let apply = "Apply to later year"

    static func matches(_ goal: String) -> Bool {
        let text = SkillDiscovery.intent(goal)
        guard ["compare ", "can i compare ", "are these ", "did the ", "has the ", "check "].contains(where: text.hasPrefix),
              !["palette", "grayscale", "colorblind", "export", "label"].contains(where: text.contains) else { return false }
        return ["years", "periods", "vintages", "year to year", "two district maps", "two vacancy maps"].contains(where: text.contains)
            || text.range(of: #"\b(?:19|20)\d\d\b.*\b(?:19|20)\d\d\b"#, options: .regularExpression) != nil
    }

    enum Plan: Sendable {
        case sources(Source, Source)
        case change(arguments: JSONValue, report: String)
    }

    static func inspect(plan: Plan?, reply: String, session: inout Session) throws -> Result {
        switch plan {
        case nil:
            var layers = try MapDiagnostics.tree(session).filter { $0.kind == "vector" }
            if layers.count > 2 {
                let selection = try session.read("host.context.get")
                let ids = selection["selected_layer_ids"]?.arrayValue ?? []
                guard selection["revision"]?.jsonText == String(session.revision), ids.count == 2 else {
                    throw Block("Select only the two district layers and attach the current selection.")
                }
                layers = layers.filter { ids.contains(.string($0.id)) }
            }
            guard layers.count == 2 else {
                return .done("Open two classified district layers with comparable years. One map cannot establish a trend.")
            }
            let periods = try layers.map { try Source($0, session) }.sorted { $0.year < $1.year }
            let first = periods[0], second = periods[1]
            guard first.year != second.year, first.crs == second.crs,
                  first.key == second.key, Set(first.records.keys) == Set(second.records.keys) else {
                throw Block("Check the two years, CRS and district keys. No trend is established.")
            }
            let question = PendingQuestion(question: """
                \(first.description)
                \(second.description)
                Matching \(first.key) values cannot prove common boundaries. Check both source records. Are the years, district boundaries, measure, denominator definition and reporting coverage comparable? Check sampling uncertainty where relevant.
                """, options: [verified, "Unknown or incompatible", keep])
            return .ask(.init(revision: session.revision, question: question, comparison: .sources(first, second)))
        case .sources(let first, let second):
            guard reply == verified else {
                return .done("No trend established. Verify dates, boundaries, denominators and reliability before comparing. Both maps are unchanged.")
            }
            let earlier = try Period(first, session), later = try Period(second, session)
            guard earlier.units == later.units, earlier.denominator == later.denominator else {
                throw Block("Check units and denominator fields. No trend is established.")
            }
            return try preview(earlier, later, session)
        case .change(let arguments, let report):
            guard reply == apply else { return .done(report + "\nBoth maps are unchanged.") }
            switch try session.submit("style.thematic.apply", arguments) {
            case .applied(let value):
                guard value == .bool(true) else { throw Block("The new binding could not be verified.") }
                return .done(applied(report, revision: session.revision))
            case .approval(let action):
                // The native assistant is an engine agent run. There every
                // classification change waits for the engine's own approval.
                return .approval(.init(action: action) { applied(report, revision: $0) })
            }
        }
    }

    private static func applied(_ report: String, revision: UInt64) -> String {
        report + "\nApplied the fixed key to the later year only. Use Undo to restore it. Run the comparison again at revision \(revision) to verify both previews and linked legends."
    }

    struct Source: Sendable {
        let layer: MapDiagnostics.Layer
        let crs, key: String
        let year: Int
        let columns: [String]
        let records: [String: [JSONValue]]
        var description: String {
            "\(year) · \(layer.title)\n\(records.count) districts · \(crs)"
        }

        init(_ layer: MapDiagnostics.Layer, _ session: Session) throws {
            self.layer = layer
            let args = JSONValue.object(["layer_id": .string(layer.id)])
            let schema = try session.read("data.layer.describe", args)
            guard let geometry = schema["geometry_type"]?.stringValue, ["POLYGON", "MULTIPOLYGON"].contains(geometry.uppercased()),
                  let crs = schema["crs"]?.stringValue, !crs.isEmpty,
                  case .integer(let rows) = schema["row_count"], (1...1000).contains(rows) else {
                throw Block("For a complete keyed comparison use polygon layers with a known CRS and 1–1,000 districts each.")
            }
            self.crs = crs
            let table = try session.read("table.page.query", .object(["layer_id": .string(layer.id), "limit": .integer(rows)]))
            let columns = table["columns"]?.arrayValue?.compactMap { $0["name"]?.stringValue } ?? []
            self.columns = columns
            let keys = columns.indices.filter { ["district_id", "geoid"].contains(columns[$0].lowercased()) }
            let years = columns.indices.filter { ["year", "vintage", "observation_year"].contains(columns[$0].lowercased()) }
            guard keys.count == 1, years.count == 1, let key = keys.first, let year = years.first,
                  let records = table["rows"]?.arrayValue, records.count == rows, table["total"] == .integer(rows) else {
                throw Block("Check the complete table. Use one district_id or GEOID and one observation year field (year, vintage or observation_year). No trend is established.")
            }
            self.key = columns[key]
            var yearsSeen = Set<Int>(), readings = [String: [JSONValue]]()
            for row in records {
                guard let cells = row["cells"]?.arrayValue, cells.count == columns.count,
                      let date = Int(cells[year].stringValue ?? cells[year].jsonText), (1000...9999).contains(date),
                      let id = Self.identifier(cells[key]), readings[id] == nil else {
                    throw Block("Check for duplicate or missing district IDs and missing observation years. No trend is established.")
                }
                yearsSeen.insert(date)
                readings[id] = cells
            }
            guard yearsSeen.count == 1, let observed = yearsSeen.first else {
                throw Block("Split mixed vintages before comparing years.")
            }
            self.year = observed
            self.records = readings
        }

        private static func identifier(_ cell: JSONValue) -> String? {
            if case .integer = cell { return cell.jsonText }
            guard let text = cell.stringValue, text.range(of: #"^[A-Za-z0-9_-]{1,48}$"#, options: .regularExpression) != nil else { return nil }
            return text
        }
    }

    struct Period: Sendable {
        let layer: MapDiagnostics.Layer
        let field, units: String
        let denominator: String?
        let year: Int
        let spec: JSONValue
        let values: [String: Double]

        init(_ source: Source, _ session: Session) throws {
            self.layer = source.layer
            self.year = source.year
            let columns = source.columns
            let args = JSONValue.object(["layer_id": .string(source.layer.id)])
            let preset: JSONValue
            do { preset = try session.read("style.thematic.get_preset", args) }
            catch { throw Block("Check the current map and classify both layers as numeric fills before comparing saved keys.") }
            guard let spec = preset["thematic"], spec["method"] != .string("categorical"), spec["size"] == nil,
                  spec["per_square_km"] == .bool(false), spec["fixed_domain"]?["cuts"]?.arrayValue != nil,
                  let units = spec["units"]?.stringValue, !units.trimmingCharacters(in: .whitespaces).isEmpty else {
                throw Block("Classify both layers as numeric fills with explicit units and saved breaks first.")
            }
            self.spec = spec
            self.units = units
            func index(_ sql: JSONValue?) throws -> Int {
                guard let name = sql?.stringValue, let i = columns.firstIndex(where: {
                    name == "\"\($0.replacingOccurrences(of: "\"", with: "\"\""))\"" ||
                    (name == $0 && name.range(of: #"^[a-zA-Z_]\w*$"#, options: .regularExpression) != nil)
                }) else { throw Block("Use an explicit numeric field for the value and any denominator.") }
                return i
            }
            let value = try index(spec["value_sql"])
            let divisor = try spec["denominator_sql"] == .null ? nil : index(spec["denominator_sql"])
            self.field = columns[value]
            self.denominator = divisor.map { columns[$0] }
            func numeric(_ cell: JSONValue) -> Double {
                cell.doubleValue ?? cell.stringValue.flatMap(Double.init) ?? .nan
            }
            self.values = try source.records.mapValues { cells in
                let base = divisor.map { numeric(cells[$0]) } ?? 1
                guard !(base < 0) else { throw Block("Check negative denominators before comparing rates.") }
                // The engine owns all exclusion counts. Only finite readings can
                // support district-level comparisons.
                return base.isFinite && base > 0 ? numeric(cells[value]) / base : .nan
            }
        }
    }
}
