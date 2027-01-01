// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Compare two reviewed, nested conditions. Only the native Geoprocessing
/// workspace can stage a new generation and add it to the map.
enum AnalysisSensitivity {
    typealias Block = MapCheck.Block
    typealias Session = MapCheck.Session
    typealias Result = MapCheck.Result
    static let compare = "Compare both"
    static let discard = "Discard"
    static let chooseA = "Review first"
    static let chooseB = "Review second"

    static func matches(_ goal: String) -> Bool {
        let text = SkillDiscovery.intent(goal)
        let words = Set(text.split { !$0.isLetter }.map(String.init))
        guard !words.isDisjoint(with: ["compare", "versus", "vs", "instead", "change", "changing", "vary", "sensitivity", "switch"]),
              words.isDisjoint(with: ["hide", "export", "palette", "style", "labels", "colors"]) else { return false }
        if words.contains("within") && words.contains("covered") { return true }
        if words.isDisjoint(with: ["compare", "versus", "vs", "sensitivity"]),
           text.split(whereSeparator: { !$0.isNumber && $0 != "." }).filter({ $0.contains(where: \.isNumber) }).count < 2 {
            return false
        }
        return !words.isDisjoint(with: ["buffer", "buffers", "radius", "radii", "nearest", "proximity", "reach", "distance"])
    }

    struct Scenarios: Sendable {
        enum Kind: String, Sendable { case nearest, boundary = "by_location", buffer }
        let kind: Kind
        let limits: [Double]
        var labels: [String] {
            switch kind {
            case .boundary: ["Within · exclude edge-only contact", "Covered by · include boundary"]
            case .nearest: limits.map { "Nearest ≤ \($0.formatted()) m" }
            case .buffer: limits.map { "Buffer radius \($0.formatted()) m" }
            }
        }

        init(_ goal: String) throws {
            let text = SkillDiscovery.intent(goal)
            if text.contains("within") && text.contains("covered") {
                guard !text.contains("buffer"), !text.contains("nearest") else {
                    throw Block("Compare one assumption at a time.")
                }
                kind = .boundary
                limits = []
                return
            }
            guard !["driving", "travel time", "walk time", "geodesic", "network distance"].contains(where: text.contains) else {
                throw Block("This check supports projected straight-line distances. Specify a planar comparison.")
            }
            let buffer = ["buffer", "radius", "radii"].contains(where: text.contains)
            guard !buffer || !text.contains("nearest") else { throw Block("Compare just one operation at a time.") }
            kind = buffer ? .buffer : .nearest
            let pattern = #"(?<![\d.,−-])\b(\d+(?:\.\d+)?)\s*(m|metres?|meters?|km|kilometres?|kilometers?)?\s+(?:to|and|or|vs\.?|versus)\s+(\d+(?:\.\d+)?)\s*(m|metres?|meters?|km|kilometres?|kilometers?)\b"#
            guard let match = try NSRegularExpression(pattern: pattern).firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
                  let a = Range(match.range(at: 1), in: text).flatMap({ Double(text[$0]) }),
                  let b = Range(match.range(at: 3), in: text).flatMap({ Double(text[$0]) }),
                  let unit = Range(match.range(at: 4), in: text),
                  let whole = Range(match.range, in: text),
                  !text.replacingCharacters(in: whole, with: "").contains(where: \.isNumber),
                  a.isFinite, b.isFinite, a != b, min(a, b) >= 0,
                  !buffer || min(a, b) > 0 else {
                throw Block("Give two distinct limits in metres or kilometres, for example 500 to 800 metres.")
            }
            let kilometres = text[unit].hasPrefix("k")
            if let other = Range(match.range(at: 2), in: text), text[other].hasPrefix("k") != kilometres {
                throw Block("Use the same units for both limits.")
            }
            // The pair may end before an alternative unit ("5 and 10 m or km").
            let rest = text.replacingCharacters(in: whole, with: " ")
            let otherScale = kilometres ? "m|metres?|meters?" : "km|kilometres?|kilometers?"
            let conflicting = #"\b(?:\#(otherScale)|miles?|mi|feet|foot|ft|yards?|yd|cm|mm|degrees?)\b"#
            guard rest.range(of: conflicting, options: .regularExpression) == nil else {
                throw Block("Use the same units for both limits.")
            }
            limits = [a, b].map { kilometres ? $0 * 1000 : $0 }
            guard limits.allSatisfy(\.isFinite) else { throw Block("Choose finite distances.") }
        }

        func operation(_ index: Int, other: Input?) throws -> JSONValue {
            var op: [String: JSONValue] = ["kind": .string(kind.rawValue)]
            if let other {
                op["other"] = .object(["layer": .string(other.layer.id), "key_column": .string(other.key)])
            } else if kind != .buffer { throw Block("Choose a second layer.") }
            switch kind {
            case .boundary:
                op["predicate"] = .string(index == 0 ? "within" : "covered_by")
                op["output"] = .object(["mode": .string("extract")])
            case .nearest:
                op["method"] = .string("planar")
                op["unit"] = .string("metres")
                op["maximum"] = .number(limits[index])
            case .buffer:
                op["settings"] = .object([
                    "radius": .object(["type": .string("fixed"), "value": .number(limits[index])]),
                    "unit": .string("metres"), "cap": .string("round"), "join": .string("round"),
                    "mitre_limit": .integer(5), "segments": .integer(16), "dissolve": .bool(false), "allow_erosion": .bool(false)
                ])
            }
            return .object(op)
        }
    }

    struct Offer: Sendable {
        let revision: UInt64
        let source, title, detail: String
        let selection: Set<Int64>
        let request: JSONValue
    }

    enum Plan: Sendable {
        case inputs(Context)
        case choice(Context, Report, Report, String)
    }

    static func inspect(_ goal: String, plan: Plan?, reply: String, session: Session) throws -> Result {
        let unchanged = "Discarded. No result layer was created."
        switch plan {
        case nil:
            let pair = try Scenarios(goal)
            guard let context = try Context.read(goal, pair, session) else {
                return .done("Select a primary vector layer, attach the selection and identify one second layer for a spatial comparison.")
            }
            let question = PendingQuestion(question: """
                \(context.description)
                \(pair.labels.joined(separator: "\n"))
                Keep the same input keys, selection and projection. Compare these two conditions without adding a layer?
                """, options: [compare, discard])
            return .ask(.init(revision: session.revision, question: question, sensitivity: .inputs(context)))
        case .inputs(let context):
            guard reply == compare else { return .done(unchanged) }
            try context.checkSelection(session)
            let first = try context.preview(0, session), second = try context.preview(1, session)
            // The report snapshot includes the *output* bytes, which may
            // differ. Recheck the keyed input fingerprints independently.
            try context.source.verify(session)
            try context.other?.verify(session)
            let report = try Report.compare(first, second, pair: context.pair)
            let detail = "EPSG \(context.epsg) · revision \(session.revision)\n" + report
            let question = PendingQuestion(question: detail + "\nWhich result should open for native review?",
                                           options: [chooseA, chooseB, discard])
            return .ask(.init(revision: session.revision, question: question,
                              sensitivity: .choice(context, first, second, detail)))
        case .choice(let context, let first, let second, let detail):
            guard reply == chooseA || reply == chooseB else { return .done(detail + "\n" + unchanged) }
            let index = reply == chooseA ? 0 : 1
            let chosen = index == 0 ? first : second
            try context.checkSelection(session)
            let refreshed = try context.preview(index, session)
            guard chosen.snapshot == refreshed.snapshot, chosen.operationID == refreshed.operationID, refreshed.rows > 0 else {
                throw Block("The chosen result changed or has no features. Compare the current layers again.")
            }
            return .sensitivity(Offer(revision: session.revision, source: context.source.layer.id,
                                      title: context.pair.labels[index], detail: detail + "\nRun a fresh preview in Geoprocessing before Add.",
                                      selection: context.rows, request: refreshed.request))
        }
    }
}
