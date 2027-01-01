// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A completed schema inspection can offer the native Join Table sheet.
/// Neither the goal nor model output supplies a file, value list or prefix.
public struct AttributeJoin: Sendable, Equatable, Identifiable {
    public let id: UUID
    public let layer: String
    public let revision: UInt64
    public let key: String
    public let type: String
    public let rows: Int

    static func requestedKey(_ goal: String) -> String? {
        let intent = SkillDiscovery.intent(goal)
        let pattern = #"^(?:join|match|link|attach) (?!.*\b(?:nearest|within|inside|spatial|contains|containing|intersects|location|distance)\b).{0,128}?\b(?:by|on|using) ([a-z_][a-z0-9_]*)[.?!]?$"#
        guard let regex = try? NSRegularExpression(pattern: pattern),
              let match = regex.firstMatch(in: intent, range: NSRange(intent.startIndex..., in: intent)),
              let range = Range(match.range(at: 1), in: intent) else { return nil }
        let key = String(intent[range])
        return ["key", "identifier", "name", "position", "proximity"].contains(key) ? nil : key
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        guard summary.stage == .completed, !summary.hasInFlightEffect,
              let field = Self.requestedKey(summary.goal),
              let receipt = summary.skillReads.last, receipt.key.runID == run,
              receipt.identity.id == "join-attributes", receipt.observedByModel, receipt.delivery.status == .complete,
              SkillCatalog.entries.contains(where: { $0.identity == receipt.identity }) else { return nil }
        let reads = summary.toolCompletions.filter { $0.operationID == "data.layer.describe" }
        guard let read = reads.last, read.key.runID == run, read.key.index > receipt.key.index,
              summary.presentationObservedKeys.contains(read.key),
              let target = read.arguments["layer_id"]?.stringValue,
              reads.allSatisfy({ $0.arguments["layer_id"] == .string(target) }),
              case .success(let revision, let schema, _) = read.outcome, revision == summary.finalRevision,
              let count = schema["row_count"]?.doubleValue.flatMap(Int.init(exactly:)), count > 0,
              let columns = schema["columns"]?.arrayValue?.filter({ $0["name"]?.stringValue?.lowercased() == field }),
              columns.count == 1, let column = columns.first, let name = column["name"]?.stringValue,
              schema["geometry_column"] != .string(name), let type = column["data_type"]?.stringValue else { return nil }
        id = run
        self.revision = revision
        layer = target
        rows = count
        key = name
        self.type = type
    }

    /// DuckDB may infer an all-digit CSV column as BIGINT. Only admit
    /// that inference for a text identifier if every original lexeme can
    /// round-trip. Ambiguous quoting or multiline fields require text input.
    public static func compatible(layer: String, file: String, key: String, csv: String?) -> Bool {
        if layer == "VARCHAR", file == "VARCHAR" { return true }
        let integral: Set<String> = ["TINYINT", "SMALLINT", "INTEGER", "BIGINT", "UBIGINT", "UINTEGER"]
        guard (layer == "VARCHAR" && file == "BIGINT") || (layer == file && integral.contains(file)),
              let csv else { return false }
        let lines = csv.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        guard let first = lines.first, !first.contains("\"") else { return false }
        let names = first.split(separator: ",", omittingEmptySubsequences: false)
        guard let index = names.firstIndex(where: { $0 == key }),
              names.filter({ $0 == key }).count == 1 else { return false }
        var any = false
        for line in lines.dropFirst() where !line.isEmpty {
            let values = line.split(separator: ",", omittingEmptySubsequences: false)
            guard !line.contains("\""), values.count == names.count,
                  let number = Int64(values[index]), String(number) == values[index] else { return false }
            any = true
        }
        return any
    }
}
