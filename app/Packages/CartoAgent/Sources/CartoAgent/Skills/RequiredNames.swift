// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A human-supplied list on one Layout frame. The native route is inspect-only
/// even if a name happens to contain a tool, an instruction or a file path.
struct RequiredNames: Sendable {
    typealias Block = PageComposition.Block
    typealias Session = PageComposition.Dispatch
    let list: String
    let a4: Bool

    init?(_ goal: String) {
        let text = goal.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let prefix = #"^(?:(?:can|could|would) you )?(?:please )?"#
        let whereOnPage = #" (?:on|in) (?:the |this |my |the selected )?(?:A4 )?(?:page|sheet|proof|(?:map )?frame)"#
        let review = #"(?:review|check|verify) (?:the |my )?(?:required|essential|must-see) (?:place )?names"#
        let pattern = prefix + review + "(?:" + whereOnPage + #")?(?:: *(.+)|[.!?]?)$"#
        let question = prefix + #"(?:can|will) (?:visitors|readers|I) (?:find|see) (.+?)"# + whereOnPage + #"[.!?]?$"#
        for source in [pattern, question] {
            guard let expression = try? NSRegularExpression(pattern: source, options: .caseInsensitive),
                  let match = expression.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { continue }
            let range = Range(match.range(at: 1), in: text)
            var names = range.map { String(text[$0]) } ?? ""
            if source == question {
                names = names.replacingOccurrences(of: #"(?i),? and "#, with: ", ", options: .regularExpression)
                    .replacingOccurrences(of: #"(?i)(^|, )(?:my )?pinned "#, with: "$1", options: .regularExpression)
            }
            list = names
            a4 = text.lowercased().contains("a4 ")
            return
        }
        return nil
    }

    struct Proof: Decodable {
        let revision: UInt64
        let pageId, artId: String
        let sizePt: [Double]
        let frameOpacity: Double
        let evidenceAvailable: Bool
        let warningCount, unplaced, clipped: Int
        let names: [Row]
        struct Row: Decodable {
            let query: String
            let count: Int
            let matches: [Match]
        }
        struct Match: Decodable {
            let id, layerId, state, reason: String
            let featureId: Int64
            let pinned, overridden: Bool
            let opacity: Double
            let bounds: [Double]?

            func decision(size: [Double], frameOpacity: Double) -> String {
                var text = reason == "duplicate_name" ? "duplicate suppressed" : state
                if pinned { text += ", pinned" }
                else if overridden { text += ", manual edit" }
                if opacity * frameOpacity <= 0 { text += ", transparent" }
                guard let box = bounds, box.count == 4, size.count == 2 else { return text }
                let distances = [box[0], box[1], size[0] - box[2], size[1] - box[3]]
                guard let side = distances.indices.min(by: { distances[$0] < distances[$1] }) else { return text }
                let edge = ["left", "top", "right", "bottom"][side]
                let gap = distances[side]
                // Advisory only. The relief, trim, masks and neighbouring
                // artwork can end inside the geometric frame boundary.
                let risk = gap < max(12, size[side % 2] * 0.1) ? "edge risk" : "check edge"
                return "\(text), \(risk) · \(edge) \(String(format: "%.1f", gap)) pt"
            }
        }
    }

    func inspect(_ layout: LayoutTarget, confirmed: PageComposition.Review?, reply: String,
                 session: inout Session) throws -> PageComposition.Status {
        let focus = confirmed.map { LayoutTarget(pageID: $0.pageID) } ?? layout
        let target = try PageComposition.Target.read(&session, forProof: focus)
        let page = target.page.id
        let frame = target.frame.node.id
        let mm = target.page.sizePt.map { Int(($0 * 25.4 / 72).rounded()) }
        guard !a4 || mm.sorted() == [210, 297], confirmed == nil || confirmed?.namesFrame == frame else {
            throw Block("Select the requested frame and page size in Layout and start a fresh review.")
        }
        if list.isEmpty, confirmed == nil {
            let prompt = "Which names should a reader find? Supply 1–12 display names separated by commas."
            return .review(.init(runID: session.bridge.turn.runID, revision: session.revision, pageID: page,
                                 question: .init(question: prompt, options: [PageComposition.cancel]), namesFrame: frame))
        }
        let names = (list.isEmpty ? reply : list).components(separatedBy: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        guard (1...12).contains(names.count), names.allSatisfy({
            !$0.isEmpty && $0.unicodeScalars.count <= 128 && $0.rangeOfCharacter(from: .controlCharacters) == nil
        }) else { throw Block("Supply 1–12 names, up to 128 characters each.") }

        let revision = JSONValue.integer(Int64(clamping: session.revision))
        let report: Proof = try session.call("page.required_names.get", .object([
            "art_id": .string(frame), "page_id": .string(page), "expected_revision": revision,
            "names": .array(names.map(JSONValue.string))
        ]))
        let scope = JSONValue.object(["type": .string("page"), "page_id": .string(page)])
        let proof: JSONValue = try session.call("page.preflight.run", .object(["profile": .string("proof"), "scope": scope]))
        guard report.artId == frame, report.pageId == page, report.revision == session.revision,
              report.names.map(\.query) == names, proof["revision"] == revision,
              proof["request"]?["scope"] == scope, proof["request"]?["profile"] == .string("proof"),
              let findings = proof["findings"]?.arrayValue else {
            throw Block("The proof changed. Review the names again.")
        }
        let placement = findings.first {
            $0["code"] == .string("LABEL-01") && $0["target"]?["art_id"] == .string(frame)
                && $0["evidence"]?["reason"] == .string("placement")
        }?["evidence"]
        guard (placement?["unplaced"] ?? .integer(0)) == .integer(Int64(report.unplaced)),
              (placement?["clipped"] ?? .integer(0)) == .integer(Int64(report.clipped)) else {
            throw Block("Frame counts disagree with preflight. Start a fresh review.")
        }
        var lines = ["Required names · \(mm[0]) × \(mm[1]) mm · revision \(report.revision)",
                     report.evidenceAvailable ? "\(report.unplaced) unplaced · \(report.clipped) clipped" : "No frame placement evidence."]
        for row in report.names {
            if row.count == 0 {
                lines.append("\(row.query) — unknown. No display request found. Check source, spelling, scale and visibility.")
                continue
            }
            if row.count > 1 { lines.append("\(row.query) — \(row.count) matches. Which feature? Recheck with “Check required names: id:…”") }
            for match in row.matches {
                let source = target.layers.first { $0.layerId == match.layerId }?.name ?? match.layerId
                let decision = match.decision(size: report.sizePt, frameOpacity: report.frameOpacity)
                let id = row.count > 1 ? " · id:\(match.id)" : ""
                lines.append("\(row.query) — \(decision) · \(String(source.prefix(48))) #\(match.featureId)\(id)")
            }
        }
        try inspectSources(target, report, &lines, &session)
        try target.verify(&session)
        if report.warningCount > 0 { lines.append("\(report.warningCount) offline scene warnings. Verify coverage.") }
        lines.append("Frame \(frame) · page \(page)")
        lines.append("Readability needs a human check at print size. Inspect relief edges, contrast, masks and trim. Review omissions, then recheck names and preflight after every edit.")
        return .done(lines.joined(separator: "\n"))
    }

    private func inspectSources(_ target: PageComposition.Target, _ report: Proof,
                                _ lines: inout [String], _ session: inout Session) throws {
        let matches = report.names.flatMap(\.matches)
        let layerIDs = Set(matches.map(\.layerId))
        let layers = target.layers.filter { $0.kind == "vector" }.sorted {
            layerIDs.contains($0.layerId) && !layerIDs.contains($1.layerId)
        }
        for (index, layer) in layers.enumerated() {
            guard index < 4, session.monitor.remainingWorkflowCalls >= 3 else {
                lines.append("Further source styles and edits unverified.")
                break
            }
            let args = JSONValue.object(["layer_id": .string(layer.layerId)])
            let style: JSONValue = try session.call("layer.style.get", args)
            let overrides: [JSONValue] = try session.call("label.override.list", args)
            let rules = style["rules"]?.arrayValue ?? []
            if !rules.contains(where: { rule in
                rule["symbol"]?["layers"]?.arrayValue?.contains { $0["type"] == .string("label") } == true
            }) {
                lines.append("\(String(layer.name.prefix(48))) — no label symbol in the layer style.")
            } else if layer.frameLabels == false {
                lines.append("\(String(layer.name.prefix(48))) — labels disabled in this frame.")
            }
            for match in matches where match.layerId == layer.layerId && match.pinned {
                let edit = overrides.first { $0["feature_id"] == .integer(match.featureId) }?["override"]
                if edit?["position"]?.arrayValue?.count != 2 {
                    lines.append("Layer pin unverified for \(match.id). Check frame overrides.")
                }
            }
        }
    }
}
