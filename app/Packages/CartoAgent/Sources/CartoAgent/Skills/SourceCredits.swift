// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A local notice supplied by a trusted document loader, keyed by the
/// original layer ID. Neither a model response nor artwork can mint one.
public struct SourceNotice: Sendable {
    let source: String
    let lines: [String]
    let required: Bool
    let courtesyLabel: String?
    let terrainDigest: String?

    public init(source: String, lines: [String], required: Bool, courtesyLabel: String? = nil,
                terrainDigest: String? = nil) {
        self.source = source
        self.lines = lines
        self.required = required
        self.courtesyLabel = required ? nil : courtesyLabel
        self.terrainDigest = terrainDigest
    }
}

/// Reconcile the selected frame with source records and page preflight.
/// Saved text can establish what is already printed, never licence terms.
struct SourceCredits: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Target = PageComposition.Target
    typealias Art = PageComposition.Art
    typealias Block = PageComposition.Block
    typealias Status = PageComposition.Status
    static let confirm = "Add credits"
    private static let localName = "Local source credits"
    private static let terms = "Credit does not establish redistribution rights."

    static func matches(_ text: String) -> Bool {
        let goal = #"(?:which sources should i credit|who should i credit(?: on (?:this|the) map)?|what attribution (?:does this map need|is required)|(?:review|check|add|place) (?:the )?(?:map |page |source )?(?:credits|attribution)(?: on (?:this|the) page)?)"#
        let pattern = #"^(?:(?:can|could|would) you )?(?:please )?"# + goal + #"[.!?]?$"#
        return text.range(of: pattern, options: .regularExpression) != nil
    }

    private struct Layer: Decodable {
        let id, name, kind: String
        let visible: Bool
        let depth: Int
        let minScale, maxScale: Double?
    }
    private struct Report {
        var lines = [String]()
        var creditIndex = [String: Int]()
        var fullText = Set<String>()
        var linked = [String]()
        var local = [String]()
        var unresolved = [String]()

        mutating func include(_ notice: SourceNotice, linked isLinked: Bool) {
            let label = notice.required ? "Required" : "Courtesy"
            let wording = notice.lines.joined(separator: "\n")
            let key = label + "\n" + wording
            if let index = creditIndex[key] {
                lines[index] = lines[index].replacingOccurrences(of: "\n" + wording, with: " · \(notice.source)\n" + wording)
            } else {
                creditIndex[key] = lines.count
                lines.append("\(label) · \(notice.source)\n\(wording)")
            }
            fullText.formUnion(notice.lines)
            if isLinked {
                for text in notice.lines where !linked.contains(text) { linked.append(text) }
            } else {
                for text in notice.courtesyLabel.map({ [$0] }) ?? notice.lines where !local.contains(text) {
                    local.append(text)
                }
            }
        }

        var summary: String { (lines + unresolved + [terms]).joined(separator: "\n") }
    }

    private let target: Target
    private let summary: String
    private let linked: [String]
    private let local: String
    private let addBlock: Bool
    private let addText: Bool
    private var pageID: String { target.page.id }
    private var frameID: String { target.frame.node.id }
    private var height: Double { target.page.sizePt[1] }
    private var width: Double { target.page.sizePt[0] }

    static func inspect(notices: [String: SourceNotice], session: inout Session) throws -> Status {
        let target = try Target.readIfFramed(&session)
        let layers: [Layer] = try session.call("layer.tree.list")
        let catalog: JSONValue = try session.call("catalog.source.list")
        var report = Report()
        let included = target.map { Set($0.layers.map(\.layerId)) }
        var hiddenDepth: Int?
        for layer in layers {
            if let hiddenDepth, layer.depth > hiddenDepth { continue }
            hiddenDepth = nil
            if let scale = target?.frame.scaleDenominator {
                if scale < (layer.minScale ?? 0) || scale > (layer.maxScale ?? .infinity) {
                    hiddenDepth = layer.depth
                    continue
                }
            } else if !layer.visible {
                hiddenDepth = layer.depth
                continue
            }
            guard layer.kind != "group", included?.contains(layer.id) != false else { continue }
            try inspect(layer, catalog: catalog, notice: notices[layer.id], session: &session, report: &report)
        }
        guard report.unresolved.isEmpty else {
            throw Block(report.summary + "\nVerify the missing notices and terms before publication. No credits were changed.")
        }
        guard let target else {
            let contents = report.lines.isEmpty ? "No visible sources to credit." : report.summary
            return .done("\(contents)\nNo frame yet. Set up a page to check the credits at its actual scale.")
        }
        return try review(target, report: report, session: &session)
    }

    private static func inspect(_ layer: Layer, catalog: JSONValue, notice: SourceNotice?,
                                session: inout Session, report: inout Report) throws {
        let layerID = JSONValue.string(layer.id)
        let args: JSONValue = .object(["layer_id": layerID])
        let owner = "Unresolved · \(String(layer.name.prefix(80)))"
        if catalog["unreadable"]?.arrayValue?.contains(where: { $0["layer_id"] == layerID }) == true {
            report.unresolved.append("\(owner) has an unreadable source record.")
            return
        }
        let record: JSONValue = try session.call("catalog.source.describe", args)
        if !record.isNull {
            guard record["layer_id"] == layerID, let snapshot = record["snapshot"],
                  let dataset = snapshot["dataset_id"]?.stringValue,
                  catalog["sources"]?.arrayValue?.contains(where: {
                      $0["layer_id"] == layerID && $0["source"]?["dataset_id"] == .string(dataset)
                  }) == true, record["provider_name"]?.stringValue != nil else {
                report.unresolved.append("\(owner) has no verified provider.")
                return
            }
            let descriptor: JSONValue = try session.call("catalog.dataset.describe", .object(["dataset_id": .string(dataset)]))
            guard descriptor["id"] == .string(dataset), descriptor["provider_id"] == snapshot["provider_id"],
                  let required = descriptor["attribution_required"]?.boolValue,
                  snapshot["licence"]?["status"] == .string("known"),
                  descriptor["licence"]?["status"] == .string("known") else {
                report.unresolved.append("\(owner) · \(dataset) has unknown or variable licence terms.")
                return
            }
            guard let text = record["attribution_text"]?.stringValue, !text.isEmpty else {
                if required { report.unresolved.append("\(owner) · \(dataset) is missing required attribution.") }
                else { report.lines.append("\(dataset) · No credit required by the recorded descriptor.") }
                return
            }
            report.include(SourceNotice(source: dataset, lines: [text], required: required), linked: true)
            if snapshot["licence"]?["restrictions"]?.arrayValue?.isEmpty != true {
                report.unresolved.append("\(owner) · Check the restrictions for \(dataset).")
            }
            return
        }
        if layer.kind == "terrain" {
            let terrain: JSONValue = try session.call("terrain.layer.get", args)
            let sources = terrain["document"]?["sources"]?.arrayValue ?? []
            guard let notice, let digest = notice.terrainDigest, sources.count == 1, let source = sources.first,
                  terrain["layer_id"] == layerID, source["revision"]?["type"] == .string("sha256"),
                  source["revision"]?["value"] == .string(digest),
                  source["provenance"]?["attribution"]?.stringValue == notice.lines.first,
                  source["provenance"]?["provider"] == .string("U.S. Geological Survey"),
                  source["provenance"]?["license"] == .string("U.S. public domain") else {
                report.unresolved.append("\(owner) · Terrain provenance is missing or changed. Verify the current source.")
                return
            }
            report.include(notice, linked: true)
        } else if let notice, notice.terrainDigest == nil, layer.kind == "vector", !notice.lines.isEmpty,
                  notice.lines.allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
            report.include(notice, linked: false)
        } else {
            report.unresolved.append("\(owner) has no verified local notice. Its licence is unknown.")
        }
    }

    private static func review(_ target: Target, report: Report, session: inout Session) throws -> Status {
        let local = report.local.sorted().joined(separator: "  /  ")
        let blocks = target.items.filter { $0.node.kind.type == "attribution" }
        let texts = target.items.filter { $0.node.kind.type == "text" }
        let printed = texts.filter { !local.isEmpty && $0.node.kind.content == local }
        guard blocks.count <= 1, printed.count <= 1 else {
            throw Block("Review multiple attribution items. Existing credits were preserved.")
        }
        let plan = Self(target: target, summary: report.summary, linked: report.linked, local: local,
                        addBlock: blocks.isEmpty && !report.linked.isEmpty, addText: printed.isEmpty && !local.isEmpty)
        for item in texts where item.node.id != printed.first?.node.id {
            let text = item.node.kind.content ?? ""
            if item.node.name == localName || report.fullText.union(report.local).contains(where: { text.contains($0) }) {
                throw Block("Existing text may duplicate a credit or refer to an earlier source. Reconcile it before adding credits.")
            }
        }
        if let text = printed.first { try plan.verifyText(text, session: &session) }
        if let block = blocks.first { try plan.verifyBlock(block, session: &session) }
        try plan.preflight(expectMissing: plan.addBlock, session: &session)
        guard plan.addBlock || plan.addText else { return try plan.finish(session: &session, reused: true) }
        guard !target.frame.node.locked else { throw Block("The frame is locked. Its credits were preserved.") }
        let size = target.page.sizePt
        guard size[0] >= 500, size[1] >= 180,
              !plan.addBlock || (report.linked.count == 1 && target.clear([220, size[1] - 27, size[0], size[1] - 13])),
              !plan.addText || target.clear([220, size[1] - 13, size[0], size[1]]) else {
            throw Block(report.summary + "\nChoose more space for these credits in Layout. Keep the exact wording.")
        }
        let proposed = (plan.addBlock ? ["Linked to the frame · " + report.linked.joined(separator: "\n")] : [])
            + (plan.addText ? ["Static text · " + local] : [])
        let question = PendingQuestion(question: report.summary + "\n\nAdd these to the footer for frame \(plan.frameID)?\n" + proposed.joined(separator: "\n"),
                                       options: [Self.confirm, "Keep page unchanged", PageComposition.cancel])
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision, pageID: plan.pageID,
                             question: question, credits: plan))
    }

    func answer(_ reply: String, session: inout Session) throws -> Status {
        if reply == "Keep page unchanged" {
            try target.verify(&session)
            return .done(summary + "\nThe page is unchanged. The proposed credits are still missing.")
        }
        guard reply == Self.confirm else { return .cancelled }
        let calls = (addText ? 2 : 0) + (addBlock ? 2 : 0) + 2
        guard session.monitor.remainingWorkflowCalls >= calls else {
            throw Block("Too few calls remain to add and verify the credits.")
        }
        let font = JSONValue.object(["family": .string("Helvetica"), "size_pt": .number(7.5)])
        if addBlock {
            let block: Art = try session.add("page.attribution.add", .object([
                "page_id": .string(pageID), "name": .string("Linked sources"), "font": font,
                "at_pt": .array([.integer(224), .number(height - 17)]),
                "scope": .object(["type": .string("frame"), "id": .string(frameID)])
            ]))
            try verifyBlock(block, session: &session)
        }
        if addText {
            let text: Art = try session.add("art.text.add", .object([
                "page_id": .string(pageID), "name": .string(Self.localName), "font": font,
                "at_pt": .array([.integer(224), .number(height - 6)]), "content": .string(local)
            ]))
            try verifyText(text, session: &session)
        }
        try preflight(expectMissing: false, session: &session)
        return try finish(session: &session, reused: false)
    }

    private func finish(session: inout Session, reused: Bool) throws -> Status {
        try target.verify(&session)
        if linked.isEmpty && local.isEmpty {
            return .done("No visible credits to add for this frame.\n" + summary)
        }
        let result = reused ? "Reused the existing page credits." : "Verified the credit text on the page."
        let reminder = local.isEmpty ? "" : " Recheck static credits after any source change."
        return .done("\(result)\(reminder)\n\(summary)")
    }

    /// An uncovered frame and an existing block both report native findings.
    /// Compare with the engine's actual credit computation, including hidden
    /// layers, scale, derived content and diagnostics, before and after edits.
    private func preflight(expectMissing: Bool, session: inout Session) throws {
        let report: JSONValue = try session.call("page.preflight.run", .object([
            "profile": .string("proof"), "scope": .object(["type": .string("page"), "page_id": .string(pageID)])
        ]))
        guard report["revision"] == .integer(Int64(session.revision)), let findings = report["findings"]?.arrayValue else {
            throw Block("Cannot verify page credit coverage at this revision.")
        }
        let evidence = findings.filter {
            $0["code"] == .string("ATTR-01") && $0["target"]?["art_id"] == .string(frameID)
                && $0["evidence"]?["reason"] == .string("uncovered_frame")
        }.compactMap { $0["evidence"] }
        if expectMissing, evidence.count == 1, let missing = evidence.first,
           missing["diagnostics"]?.arrayValue?.isEmpty == true,
           Set(missing["credits"]?.arrayValue ?? []) == Set(linked.map(JSONValue.string)) { return }
        guard !expectMissing && evidence.isEmpty else {
            throw Block("Preflight found missing, conflicting or unresolved attribution. Review the source records.")
        }
    }

    private func visible(_ item: Art, layout: JSONValue?, added: Bool) -> Bool {
        guard item.pageId == pageID, item.parentId == nil, item.node.visible, layout?["overset"] == .bool(false),
              (layout?["visible_glyph_count"]?.doubleValue ?? 0) > 0,
              let box = layout?["page_bounds_pt"]?.arrayValue?.compactMap(\.doubleValue), box.count == 4 else { return false }
        return box[0] >= (added ? 220 : 0) && box[1] >= (added ? height - 27 : 0) && box[2] <= width && box[3] <= height
    }

    private func verifyText(_ item: Art, session: inout Session) throws {
        let layout: JSONValue = try session.call("art.text_layout.get", .object(["art_id": .string(item.node.id)]))
        guard item.node.kind.content == local, visible(item, layout: layout, added: addText),
              layout["lines"]?.arrayValue?.compactMap({ $0["text"]?.stringValue }).joined(separator: "\n") == local else {
            throw Block("Check the local credits for missing text, clipping or overflow.")
        }
    }

    private func verifyBlock(_ item: Art, session: inout Session) throws {
        let result: JSONValue = try session.call("page.attribution.get", .object(["art_id": .string(item.node.id)]))
        let kind = result["node"]?["kind"]
        let scope = kind?["scope"]
        let frame = scope?["type"] == .string("frame") && scope?["id"] == .string(frameID)
        let page = scope?["type"] == .string("page") && target.items.filter { $0.node.kind.type == "frame" }.count == 1
        guard frame || (!addBlock && page), result["page_id"] == .string(pageID),
              result["node"]?["id"] == .string(item.node.id), result["stale"] == .bool(false),
              result["diagnostics"]?.arrayValue?.isEmpty == true, result["current"] == kind?["credits"],
              Set(result["current"]?.arrayValue ?? []) == Set(linked.map(JSONValue.string)),
              visible(item, layout: result["layout"], added: addBlock) else {
            throw Block("Linked attribution is stale, incomplete or hidden. Review its sources and regenerate in Layout.")
        }
        let manual = (kind?["prefix"]?.stringValue ?? "") + (kind?["suffix"]?.stringValue ?? "")
        if !local.isEmpty && manual.contains(local) { throw Block("A manual credit already appears in the attribution block.") }
    }
}
