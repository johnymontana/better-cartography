// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The configured rows include manual order, hidden and filtered samples. The
/// layout has the actual column order and overflow. Join by full rule identity,
/// never by label or the position of a row before a classification change.
struct LegendReview: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Block = PageComposition.Block
    typealias Status = PageComposition.Status
    static let confirm = "Restore source label"

    enum Request: Sendable {
        case inspect
        case restore(Int?)

        init?(_ text: String) {
            let start = #"^(?:(?:can|could|would) you )?(?:please )?"#
            let key = #"(?:this |the |my |the selected |selected )?(?:linked |map )?(?:legend|key)"#
            let check = #"(?:check|review|audit|verify) "# + key + #"(?: for (?:accuracy|overflow)| against (?:the |my )?(?:map|frame))?"#
            let context = #"(?:i changed the [\p{L} ]{0,60}breaks and edited the (?:key|legend) by hand\. )?"#
            let accurate = context + "is " + key + #"(?: still)? (?:accurate|correct)"#
            let match = "does " + key + #" (?:still )?match (?:the |my |this )?(?:map|frame|symbols|breaks)"#
            if text.range(of: start + "(?:" + check + "|" + accurate + "|" + match + #")[.!?]?$"#, options: .regularExpression) != nil ||
                text.range(of: #"^i changed the [\p{L} ]{0,60}breaks and edited the (?:key|legend) by hand\. is it still accurate\??$"#,
                           options: .regularExpression) != nil {
                self = .inspect
            } else if text.range(of: start + #"restore (?:the )?source label (?:in|for|on) "# + key + #"(?: entry [1-9][0-9]{0,2})?[.!?]?$"#,
                                 options: .regularExpression) != nil {
                self = .restore(Int(text.filter(\.isNumber)))
            } else { return nil }
        }
    }

    private struct Selection: Decodable, Equatable, Sendable {
        let selectedArtIds: [String]
        let activePageId: String?
        let revision: UInt64?
        let stale: [JSONValue]
    }
    fileprivate struct ID: Decodable, Hashable, Sendable {
        let layerId, ruleName: String
        let ruleIndex: Int
        var arguments: JSONValue {
            .object(["layer_id": .string(layerId), "rule_index": .integer(Int64(ruleIndex)), "rule_name": .string(ruleName)])
        }
    }
    fileprivate struct Row: Decodable, Equatable, Sendable {
        let entryId: ID
        let sourceLabel, layerName, sampleKind: String
        var label: String
        let hidden: Bool
        var overrideId: String?
    }
    private struct Sources: Decodable, Sendable {
        struct Orphan: Decodable, Equatable, Sendable {
            let entry: ID
            let label: String?
            let order: Int?
            let hidden, detached: Bool?
        }
        let revision: UInt64
        let entries: [Row]
        let orphans: [String: Orphan]
    }
    private struct Legend: Decodable {
        struct Node: Decodable {
            struct Kind: Decodable { let entriesPolicy: String }
            let id: String
            let kind: Kind
        }
        struct Entry: Decodable {
            let id: ID
            let label, sampleKind: String
            let column, row: Int
        }
        let node: Node
        let pageId, frameId: String
        let entries: [Entry]
        let entryCount: Int
        let overflow: [ID]
        let diagnostics: [String]
    }

    private let selection: Selection
    private let legendID, frameID, pageID: String
    private let sources: Sources
    private let target: Row
    private let position: Int

    static func inspect(_ layout: LayoutTarget, request: Request, session: inout Session) throws -> Status {
        let selection: Selection = try session.call("host.selection.get")
        let items: [PageComposition.Art] = try session.call("art.tree.list")
        let candidates = items.filter {
            $0.node.kind.type == "legend" && (selection.selectedArtIds.isEmpty || selection.selectedArtIds == [$0.node.id])
                && (selection.activePageId == nil || selection.activePageId == $0.pageId)
                && (layout.pageID == nil || layout.pageID == $0.pageId)
        }
        guard selection.stale.isEmpty, candidates.count == 1, let item = candidates.first,
              selection.selectedArtIds.isEmpty && selection.activePageId == nil || selection.revision == session.revision else {
            throw Block("Select one current linked legend in Layout and attach the selection.")
        }
        guard let frameID = item.node.kind.frame?.stringValue,
              let linked = items.first(where: { $0.node.id == frameID && $0.pageId == item.pageId && $0.node.kind.type == "frame" }),
              [item, linked].allSatisfy({ $0.node.visible && !$0.node.locked && $0.parentId == nil }) else {
            throw Block("The legend or its frame is missing, hidden, locked or grouped.")
        }

        let frameArgs: JSONValue = .object(["art_id": .string(frameID)])
        let frame: PageComposition.Frame = try session.call("art.frame.get", frameArgs)
        struct Layers: Decodable { let artId: String; let layers: [PageComposition.Target.Layer] }
        let tree: Layers = try session.call("art.frame_override.list", frameArgs)
        let args: JSONValue = .object(["art_id": .string(item.node.id)])
        let legend: Legend = try session.call("page.legend.get", args)
        let sources: Sources = try session.call("page.legend_override.list", args)
        guard tree.artId == frameID, frame.node.id == frameID, frame.pageId == item.pageId, frame.scaleDenominator > 0,
              legend.node.id == item.node.id, legend.frameId == frameID, legend.pageId == item.pageId,
              sources.revision == session.revision else { throw Block("Check the legend link and revision.") }
        let coding = try coding(for: tree.layers, scale: frame.scaleDenominator, sources: sources, session: &session)
        let report = try compare(legend, sources, coding)
        guard session.monitor.currentRevision() == session.revision else { throw Block("The map changed during review.") }
        let edits = legend.entries.enumerated().compactMap { i, entry -> (Int, Row)? in
            guard let row = sources.entries.first(where: { $0.entryId == entry.id }),
                  row.overrideId != nil, row.label != row.sourceLabel else { return nil }
            return (i + 1, row)
        }
        guard case .restore(let number) = request else {
            guard let first = edits.first else { return .done(report) }
            return .done(report + "\nTo review one change, ask “Restore the source label for legend entry \(first.0)”.")
        }
        let matches = edits.filter { number == nil || $0.0 == number }
        guard matches.count == 1, let (position, row) = matches.first, safe(row.label), safe(row.sourceLabel) else {
            throw Block("Choose one numbered, printed entry with a manual label. Review long or unusual wording in Layout.")
        }
        let plan = Self(selection: selection, legendID: item.node.id, frameID: frameID, pageID: item.pageId,
                        sources: sources, target: row, position: position)
        let prompt = "Legend “\(show(item.node.name))” · entry \(position) · \(show(row.layerName))\n"
            + "Replace “\(row.label)” with “\(row.sourceLabel)” and follow future source changes? Keep order, visibility and all other labels."
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision, pageID: item.pageId,
                             question: PendingQuestion(question: prompt, options: [confirm, PageComposition.cancel]), legend: plan))
    }

    func answer(_ reply: String, session: inout Session) throws -> Status {
        guard reply == Self.confirm else { return .cancelled }
        let current: Selection = try session.call("host.selection.get")
        guard current == selection, session.monitor.remainingWorkflowCalls >= 3 else {
            throw Block("The selection changed or too few checks remain. Review the legend again.")
        }
        let changed: Bool = try session.add("page.legend_override.apply", .object([
            "art_id": .string(legendID), "expected_revision": .integer(Int64(session.revision)),
            "action": .object(["op": .string("set"), "entry_id": target.entryId.arguments, "label": .null])
        ]))
        let args: JSONValue = .object(["art_id": .string(legendID)])
        let check: Sources = try session.call("page.legend_override.list", args)
        let layout: Legend = try session.call("page.legend.get", args)
        var expected = sources.entries
        // Removing the last custom property can also remove the override ID.
        guard changed, check.revision == session.revision, check.entries.count == expected.count,
              let i = expected.firstIndex(of: target) else { throw Block("Could not verify the label edit.") }
        expected[i].label = target.sourceLabel
        if check.entries[i].overrideId == nil { expected[i].overrideId = nil }
        guard check.entries == expected, check.orphans == sources.orphans,
              layout.node.id == legendID, layout.frameId == frameID, layout.pageId == pageID,
              layout.entries.indices.contains(position - 1), layout.entries[position - 1].id == target.entryId,
              layout.entries[position - 1].label == target.sourceLabel, session.monitor.currentRevision() == session.revision
        else { throw Block("Could not verify the printed label and preserved entries.") }
        return .done("Restored “\(target.sourceLabel)” on entry \(position). Other labels, order and visibility are unchanged. Use Undo to revert. Check the printed key against the map in Layout.")
    }
}

private extension LegendReview {
    struct Classification: Decodable {
        struct Spec: Decodable { let units: String }
        struct Band: Decodable {
            let label, category: String?
            let lowerInclusive, upperExclusive: Double?
        }
        struct Summary: Decodable {
            let rows, nulls, zeroDenominators, nonFinite, invalid: Int
            let counts: [Int]
        }
        let spec: Spec
        let classes: [Band]
        let summary: Summary
        let sizes: JSONValue?

        func note(for row: Row) -> String {
            let i = row.entryId.ruleIndex
            if i == classes.count { return "missing \(summary.nulls)" }
            if i == classes.count + 1 {
                return "zero denominator \(summary.zeroDenominators), non-finite \(summary.nonFinite), other invalid \(summary.invalid) share one sample"
            }
            guard classes.indices.contains(i), summary.counts.indices.contains(i) else { return "check unknown class" }
            let band = classes[i]
            var notes = ["\(summary.counts[i]) rows"]
            if sizes == nil, band.category == nil {
                var bounds = [String]()
                if let a = band.lowerInclusive { bounds.append("≥ \(number(a))") }
                if let b = band.upperExclusive { bounds.append("< \(number(b))") }
                if !bounds.isEmpty { notes.append(bounds.joined(separator: " and ")) }
                if (band.lowerInclusive ?? -.infinity) <= 0 && (band.upperExclusive ?? .infinity) > 0 {
                    notes.append("includes numeric zero")
                }
            }
            if spec.units.isEmpty { notes.append("units unspecified") }
            else {
                notes.append("units \(show(spec.units))")
                if !row.label.contains(spec.units) { notes.append("units absent from label, check heading") }
            }
            if sizes == nil, band.label != row.sourceLabel { notes.append("source differs from saved class") }
            return notes.joined(separator: ", ")
        }

        private func number(_ n: Double) -> String {
            var value = String(n)
            if value.hasSuffix(".0") { value.removeLast(2) }
            return value + (spec.units == "%" ? "%" : "")
        }
    }

    struct Coding {
        var hidden = Set<String>()
        var outOfScale = Set<ID>()
        var thematic = [String: Classification]()
        var order = [ID]()
        var notes = [String]()
    }

    private static func coding(for layers: [PageComposition.Target.Layer], scale: Double,
                       sources: Sources, session: inout Session) throws -> Coding {
        struct Style: Decodable {
            struct Rule: Decodable { let name: String; let minScale, maxScale: Double? }
            let rules: [Rule]
        }
        struct Inspection: Decodable { let revision: UInt64; let binding: Classification? }
        var coding = Coding()
        var hiddenDepth: Int?
        let rows = Dictionary(grouping: sources.entries, by: { $0.entryId.layerId })
        for layer in layers {
            if let depth = hiddenDepth, layer.depth <= depth { hiddenDepth = nil }
            if !layer.frameVisible && hiddenDepth == nil { hiddenDepth = layer.depth }
            if hiddenDepth != nil { coding.hidden.insert(layer.layerId) }
            guard layer.kind != "group" else { continue }
            let ids = (rows[layer.layerId] ?? []).map(\.entryId).sorted { $0.ruleIndex < $1.ruleIndex }
            coding.order += ids
            if ids.isEmpty && hiddenDepth == nil {
                coding.notes.append("No configured sample for \(show(layer.name)). Check the layer in Layout.")
            }
            guard layer.kind == "vector", !ids.isEmpty else { continue }
            guard session.monitor.remainingWorkflowCalls >= 2 else {
                throw Block("Too many layers to verify every sample in one review. Check individual styles in Layout.")
            }
            let args: JSONValue = .object(["layer_id": .string(layer.layerId)])
            let style: Style = try session.call("layer.style.get", args)
            let result: Inspection = try session.call("style.thematic.get", args)
            guard result.revision == session.revision else { throw Block("The classification changed.") }
            if let binding = result.binding {
                coding.thematic[layer.layerId] = binding
                coding.notes.append("\(show(layer.name)) · saved classification, \(binding.summary.rows) rows. Counts are layer-wide.")
            }
            for id in ids {
                guard style.rules.indices.contains(id.ruleIndex), style.rules[id.ruleIndex].name == id.ruleName else {
                    throw Block("A legend sample no longer matches its source rule.")
                }
                let rule = style.rules[id.ruleIndex]
                if scale < (rule.minScale ?? 0) || scale > (rule.maxScale ?? .infinity) { coding.outOfScale.insert(id) }
            }
        }
        return coding
    }

    private static func compare(_ legend: Legend, _ sources: Sources, _ coding: Coding) throws -> String {
        let printed = legend.entries.map(\.id)
        let all = sources.entries.map(\.entryId)
        let listed = Set(printed + legend.overflow)
        let ordered = sources.entries.filter { !$0.hidden && listed.contains($0.entryId) }.map(\.entryId)
        guard Set(all).count == all.count, Set(coding.order) == Set(all),
              ordered == printed + legend.overflow, listed.count == legend.entryCount else {
            throw Block("The printed order or number of samples disagrees with the configured legend.")
        }
        let positions = Dictionary(uniqueKeysWithValues: printed.enumerated().map { ($1, $0) })
        let overflow = Set(legend.overflow)
        var lines = ["Linked legend · \(printed.count) printed · \(overflow.count) overflow · \(sources.orphans.count) orphaned"]
        lines += coding.notes
        if coding.order != all { lines.append("Manual order differs from the map’s layer and rule order.") }
        for row in sources.entries {
            let id = row.entryId
            var details = [String]()
            if let i = positions[id] {
                let entry = legend.entries[i]
                guard entry.label == row.label, entry.sampleKind == row.sampleKind else {
                    throw Block("Printed entry \(i + 1) disagrees with its configured label or sample.")
                }
                details.append("\(i + 1). Column \(entry.column + 1), row \(entry.row + 1)")
            } else if row.hidden { details.append("Manually hidden") }
            else if overflow.contains(id) { details.append("Overflow") }
            else if legend.node.kind.entriesPolicy == "visible_in_frame" { details.append("Filtered by frame visibility or scale") }
            else { details.append("Missing from layout") }
            if coding.hidden.contains(id.layerId) { details.append("layer hidden in frame") }
            if coding.outOfScale.contains(id) { details.append("rule outside frame scale") }
            details.append("\(show(row.layerName)) \(row.sampleKind) “\(show(row.label))”")
            if row.label != row.sourceLabel { details.append("manual wording, source “\(show(row.sourceLabel))”") }
            if let binding = coding.thematic[id.layerId] { details.append(binding.note(for: row)) }
            lines.append(details.joined(separator: " · "))
        }
        for orphan in sources.orphans.sorted(by: { $0.key < $1.key }).map(\.value) {
            lines.append("Orphan “\(show(orphan.label ?? orphan.entry.ruleName))” has no active link. Reconcile manually in Layout.")
        }
        lines += legend.diagnostics.map { "Sample warning · \(show($0))" }
        lines.append("Check swatch colours, columns and type against a page proof in Layout. Rule visibility alone cannot establish which features are in view.")
        let text = lines.joined(separator: "\n")
        guard text.utf8.count <= 8192 else { throw Block("This key is too long to show every discrepancy. Review the complete legend in Layout.") }
        return text
    }

    static func safe(_ text: String) -> Bool {
        !text.isEmpty && text.utf8.count <= 180 && text.rangeOfCharacter(from: .controlCharacters) == nil
    }

    static func show(_ text: String) -> String {
        let clean = text.components(separatedBy: .controlCharacters).joined(separator: " ")
        return clean.utf8.count <= 180 ? clean : String(decoding: clean.utf8.prefix(177), as: UTF8.self) + "…"
    }
}
