// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A live native draft, with no save, publish or artwork operation.
public struct MapDescriptionDraft: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let revision: UInt64
    public let pageID, frameID: String
    public let attachedFrame: Bool
    public let short, detailed, review: String
}

struct MapDescription: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Status = PageComposition.Status
    typealias Block = PageComposition.Block

    static func matches(_ text: String) -> Bool {
        let map = #"(?:this|the|my|the selected) (?:[\p{L}-]+ ){0,3}(?:map|map frame|frame)"#
        let request = #"(?:write|draft|prepare|create) (?:a |an )?(?:alt text|alternative text|short description|long description|accessible description)(?: and (?:a )?(?:longer|detailed|long) (?:explanation|description))? (?:for|of) "#
        let reader = #"(?: for (?:readers who cannot see it|a screen reader|blind readers|voiceover))?"#
        let pattern = #"^(?:(?:can|could|would) you )?(?:please )?(?:"# + request + "|describe )" + map + reader + #"[.!?]?$"#
        return text.range(of: pattern, options: .regularExpression) != nil
    }

    private struct Selection: Decodable, Sendable, Equatable {
        let selectedArtIds: [String]
        let activePageId: String?
        let revision: UInt64?
        let stale: [JSONValue]
    }

    private let frame: PageComposition.Frame
    private let selection: Selection
    private let legendNote: String
    private let evidence: Evidence

    static func inspect(_ layout: LayoutTarget, session: inout Session) throws -> Status {
        let selection: Selection = try session.call("host.selection.get")
        let target = try PageComposition.Target.read(&session)
        let frame = target.frame
        guard selection.stale.isEmpty,
              selection.selectedArtIds.isEmpty || selection.selectedArtIds == [frame.node.id],
              selection.activePageId == nil || selection.activePageId == frame.pageId,
              layout.pageID == nil || layout.pageID == frame.pageId,
              selection.selectedArtIds.isEmpty && selection.activePageId == nil || selection.revision == session.revision else {
            throw Block("Select a current frame in Layout.")
        }
        let layers: [Layer] = try session.call("layer.tree.list")
        let visible = eligible(layers, target: target)
        guard !visible.isEmpty else { throw Block("Choose a frame with a visible, unprotected vector layer.") }
        let legends = target.items.filter {
            $0.node.kind.type == "legend" && $0.node.kind.frame == .string(frame.node.id)
                && $0.node.visible && $0.parentId == nil
        }
        guard legends.count <= 1 else { throw Block("Resolve the frame’s multiple linked keys before describing it.") }
        var legendNote = "No visible linked key was verified."
        var printed = Set<String>()
        if let legend = legends.first {
            struct Legend: Decodable {
                struct Entry: Decodable {
                    struct ID: Decodable { let layerId: String }
                    let id: ID
                }
                let frameId, pageId: String
                let entries: [Entry]
                let overflow, diagnostics: [JSONValue]
            }
            let record: Legend = try session.call("page.legend.get", .object(["art_id": .string(legend.node.id)]))
            guard record.frameId == frame.node.id, record.pageId == frame.pageId else { throw Block("The key’s frame changed.") }
            printed = Set(record.entries.map(\.id.layerId))
            legendNote = record.overflow.isEmpty && record.diagnostics.isEmpty
                ? "Compare the wording with the linked key."
                : "The key reports overflow or symbol warnings. Check it in Layout."
        }
        guard visible.count + 7 <= session.monitor.remainingWorkflowCalls else {
            throw Block("Too many sources to verify. Choose a simpler frame for description.")
        }
        var classified: [(String, Binding)] = []
        for id in visible {
            struct Reading: Decodable { let revision: UInt64; let binding: Binding? }
            let read: Reading = try session.call("style.thematic.get", .object(["layer_id": .string(id)]))
            guard read.revision == session.revision else { throw Block("The mapping changed.") }
            if let binding = read.binding { classified.append((id, binding)) }
        }
        guard classified.count == 1 || (classified.isEmpty && visible.count == 1) else {
            throw Block("Choose a frame with one mapped measure. Its layers could describe different populations.")
        }
        let id = classified.first?.0 ?? visible[0]
        if !legends.isEmpty && !printed.contains(id) { legendNote = "The linked key omits this layer. Check its meaning." }
        let evidence = try inspectValues(layer: id, binding: classified.first?.1, session: &session)
        let plan = Self(frame: frame, selection: selection, legendNote: legendNote, evidence: evidence)
        let question = PendingQuestion(question: "What does this frame compare, where and when? Enter measure | place | period. For example, Vacancy rate | Harbor districts | 2025. Use ? for an unknown place or period. Include only public wording.",
                                       options: [PageComposition.cancel])
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision,
                             pageID: frame.pageId, question: question, description: plan))
    }

    private struct Layer: Decodable {
        let id, kind: String
        let depth: Int
        let minScale, maxScale: Double?
        let opacity: Double
        let assistantProtected: Bool
    }

    /// Target has applied frame visibility and hidden groups. Shared opacity,
    /// layer and group scale limits remain in force at the linked frame scale.
    private static func eligible(_ layers: [Layer], target: PageComposition.Target) -> [String] {
        let shown = Set(target.layers.map(\.layerId))
        var excluded: Int?
        var result = [String]()
        let scale = target.frame.scaleDenominator
        for layer in layers {
            if let excluded, layer.depth > excluded { continue }
            excluded = nil
            guard !layer.assistantProtected, layer.opacity > 0, scale >= (layer.minScale ?? 0),
                  scale <= (layer.maxScale ?? .infinity) else { excluded = layer.depth; continue }
            if layer.kind == "vector", shown.contains(layer.id) { result.append(layer.id) }
        }
        return result
    }

    private struct Binding: Decodable {
        struct Spec: Decodable {
            let valueSql, units, method: String
            let denominatorSql: String?
            let perSquareKm: Bool
        }
        struct Summary: Decodable {
            let rows, nulls, zeroDenominators, invalid, nonFinite: Int
        }
        struct Band: Decodable { let upperExclusive: Double? }
        let classes: [Band]
        let spec: Spec
        let summary: Summary
    }

    struct Evidence: Sendable {
        let rows: Int
        var units, comparison: String?
        var zeros, missing, invalid: Int?

        var finding: String {
            guard let zeros, let missing, let invalid else { return "The distribution has not been verified." }
            let usable = rows - missing - invalid
            return comparison ?? "Across the full layer, \(usable) of \(rows) records have usable values, including \(zeros) at zero."
        }

        var detail: String {
            guard let zeros, let missing, let invalid else {
                return "Coverage or classification could not be verified. No comparison between areas is established."
            }
            let usable = rows - missing - invalid
            let counted = zeros == 1 ? "one is zero" : "\(zeros) are zero"
            let other = usable - zeros == 1 ? "one is nonzero" : "\(usable - zeros) are nonzero"
            let coverage = "The layer has \(rows) records. Of \(usable) usable values, \(counted) and \(other)."
            let absent = missing == 1 ? "One record has missing data." : "\(missing) records have missing data."
            let divisor = invalid == 1 ? "One record has a zero denominator." : "\(invalid) records have a zero denominator."
            return coverage + " " + absent + (invalid > 0 ? " " + divisor + " A rate cannot be calculated for a zero denominator." : "")
        }
    }

    private struct Schema: Decodable {
        struct Column: Decodable { let name, dataType: String }
        let columns: [Column]
        let rowCount: Int

        /// Use only simple numeric column references. Never copy stored SQL,
        /// free-form units, attribute values, labels or file names to the draft.
        func field(_ expression: String) -> String? {
            var name = expression.trimmingCharacters(in: .whitespaces)
            if name.hasPrefix("\""), name.hasSuffix("\""), name.count >= 2 { name = String(name.dropFirst().dropLast()) }
            let allowed = ["TINYINT", "SMALLINT", "INTEGER", "BIGINT", "UTINYINT", "USMALLINT", "UINTEGER", "UBIGINT", "FLOAT", "DOUBLE"]
            guard name.range(of: #"^[a-zA-Z_][a-zA-Z_0-9]{0,62}$"#, options: .regularExpression) != nil,
                  columns.contains(where: { $0.name == name && allowed.contains($0.dataType.uppercased()) }) else { return nil }
            return "\"\(name)\""
        }
    }

    private static func inspectValues(layer: String, binding: Binding?, session: inout Session) throws -> Evidence {
        let schema: Schema = try session.call("data.layer.describe", .object(["layer_id": .string(layer)]))
        var evidence = Evidence(rows: schema.rowCount)
        guard let binding else { return evidence }
        let spec = binding.spec
        evidence.units = ["%": "percent", "percent": "percent", "ratio": "a ratio", "people": "people",
                          "visitors": "visitors", "km": "kilometres", "m": "metres"][spec.units.lowercased()]
        // Only describe the whole layer when the current rows and saved
        // classification reconcile. Never project a partial page onto the map.
        let saved = binding.summary
        let base = spec.valueSql.replacingOccurrences(of: #"^\s*100(?:\.0+)?\s*\*\s*"#, with: "", options: .regularExpression)
        guard (1...100_000).contains(schema.rowCount), saved.rows == schema.rowCount,
              saved.invalid == 0, saved.nonFinite == 0, !spec.perSquareKm, spec.method != "categorical",
              let value = schema.field(base) else { return evidence }
        let divisor: String
        if let sql = spec.denominatorSql {
            guard let column = schema.field(sql) else { return evidence }
            divisor = column
        } else { divisor = "1" }

        // TablePage.total counts all matches before pagination. Start beyond
        // the last possible match to keep every cell out of history and chat.
        func count(_ predicate: String, _ session: inout Session) throws -> Int {
            struct Page: Decodable { let total: Int; let rows: [JSONValue] }
            let result: Page = try session.call("table.page.query", .object([
                "layer_id": .string(layer), "filter": .string(predicate), "limit": .integer(1),
                "offset": .integer(Int64(schema.rowCount))
            ]))
            guard result.rows.isEmpty, (0...schema.rowCount).contains(result.total) else {
                throw Block("The table changed. Check the source before describing it.")
            }
            return result.total
        }
        let missing = try count("\(value) IS NULL OR \(divisor) IS NULL", &session)
        let invalid = try count("\(value) IS NOT NULL AND \(divisor) = 0", &session)
        let ratio = "(\(value)::DOUBLE / NULLIF(\(divisor)::DOUBLE, 0))"
        let valid = "isfinite(\(value)::DOUBLE) AND isfinite(\(divisor)::DOUBLE) AND isfinite(\(ratio))"
        let zero = try count("\(valid) AND \(ratio) = 0", &session)
        let other = try count("\(valid) AND \(ratio) <> 0", &session)
        guard missing == saved.nulls, invalid == saved.zeroDenominators,
              missing + invalid + zero + other == schema.rowCount else { return evidence }
        if let cut = binding.classes.first?.upperExclusive, let units = evidence.units, zero + other > 0 {
            let factor = base == spec.valueSql ? "1.0" : "100.0"
            let expression = "(\(factor) * \(value)::DOUBLE / NULLIF(\(divisor)::DOUBLE, 0))"
            let higher = try count("\(valid) AND \(expression) >= \(cut)", &session)
            guard higher <= zero + other else { return evidence }
            let threshold = String(cut).replacingOccurrences(of: #"\.0$"#, with: "", options: .regularExpression)
            let suffix = units == "a ratio" ? "" : " " + units
            evidence.comparison = "In the full layer, \(higher) of \(zero + other) usable values are at least \(threshold)\(suffix)."
        }
        evidence.zeros = zero
        evidence.missing = missing
        evidence.invalid = invalid
        return evidence
    }

    func answer(_ reply: String, session: inout Session) throws -> Status {
        let parts = reply.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        guard parts.count == 3, parts[0] != "?", parts.allSatisfy({
            !$0.isEmpty && $0.utf8.count <= 100 && $0.rangeOfCharacter(from: .controlCharacters) == nil
        }) else { throw Block("Enter measure | place | period, with ? for an unknown place or period.") }
        let current: Selection = try session.call("host.selection.get")
        guard current == selection, session.monitor.currentRevision() == session.revision else {
            throw Block("The frame selection changed. Start a fresh description.")
        }
        let place = parts[1] == "?" ? " (location unconfirmed)" : " in \(parts[1])"
        let period = parts[2] == "?" ? " (period unconfirmed)" : ", \(parts[2])"
        let subject = "\(parts[0])\(place)\(period)."
        let short = subject + " " + evidence.finding
        let units = evidence.units.map { $0 == "percent" ? "Values are percentages." : "Values are expressed as \($0)." } ?? "Confirm the units before sharing."
        let orientation = frame.rotationDeg == 0 ? "" : " The frame is rotated."
        let context = "The map scale is about 1 to \(frame.scaleDenominator.formatted(.number.precision(.fractionLength(0)))).\(orientation)"
        let detailed = [subject, units, evidence.finding, evidence.detail, context,
                        "The frame may show only part of the layer. These counts do not establish a spatial pattern."].joined(separator: " ")
        let notes = legendNote + " Check the location, dates and main finding with a reader. Nothing is embedded or published."
        return .description(.init(id: session.bridge.turn.runID, revision: session.revision,
                                  pageID: frame.pageId, frameID: frame.node.id, attachedFrame: !selection.selectedArtIds.isEmpty,
                                  short: short, detailed: detailed, review: notes))
    }
}
