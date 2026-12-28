// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Selection from the native Layout workspace. Its inspector closes when
/// Assistant opens, so host.selection.get may no longer carry an active page.
public struct LayoutTarget: Equatable, Sendable {
    let pageID: String?
    let outputIntent: String

    public init(pageID: String? = nil, outputIntent: String = "") {
        self.pageID = pageID
        self.outputIntent = outputIntent.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Preflight can resolve a single page without a Layout selection. If
    /// the user did select a page, clearing or changing it invalidates review.
    public func stillTargets(_ reviewedPageID: String, selection: String?) -> Bool {
        guard pageID == nil || pageID == reviewedPageID else { return false }
        return selection == reviewedPageID || (selection == nil && pageID == nil)
    }
}

struct PagePreflight: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Block = PageComposition.Block
    typealias Art = PageComposition.Art

    let page: PageComposition.Page
    let frameIDs: [String]
    let errors: Int
    let message: String

    static func matches(_ text: String) -> Bool {
        let ready = #"(?:can i send (?:this|this page|the page|this map) to print|is (?:this|this page|my map) (?:print[ -]ready|ready (?:for|to) print))"#
        let inspect = #"(?:preflight|check|review) (?:the |this |my |selected |the selected )?(?:page|page proof|print proof)(?: for (?:print|pdf/x-4))?"#
        return text.range(of: #"^(?:(?:can|could|would) you )?(?:please )?(?:"# + ready + "|" + inspect + #")[.!?]?$"#,
                          options: .regularExpression) != nil
    }

    private struct Selection: Decodable {
        let stale: [JSONValue]
        let activePageId: String?
        let selectedArtIds: [String]
        let revision: UInt64?
    }

    static func inspect(_ layout: LayoutTarget, proof: Bool, session: inout Session) throws -> Self {
        let selection: Selection = try session.call("host.selection.get")
        let pages: [PageComposition.Page] = try session.call("page.tree.list")
        let items: [Art] = try session.call("art.tree.list")
        let selected = Set(selection.selectedArtIds)
        let selectedItems = items.filter { selected.contains($0.node.id) }
        var targets = Set(selectedItems.map(\.pageId))
        if let active = selection.activePageId { targets.insert(active) }
        if let pageID = layout.pageID { targets.insert(pageID) }
        guard selection.stale.isEmpty, selectedItems.count == selected.count, targets.count <= 1,
              selected.isEmpty && selection.activePageId == nil || selection.revision == session.revision,
              let page = pages.first(where: { targets.contains($0.id) || (targets.isEmpty && pages.count == 1) }),
              page.sizePt.count == 2, page.sizePt.allSatisfy({ $0 > 0 }) else {
            throw Block("Select one current page in Layout and attach the selection.")
        }
        let visible = visibleArt(items.filter { $0.pageId == page.id })
        let frames = visible.filter { $0.node.kind.type == "frame" }
        var checks = try reviewLayout(page, visible, frames, &session)
        if frames.isEmpty { checks.append("No visible map frame. Check that this is the intended page.") }

        let profile = proof ? "proof" : "pdfx4"
        let scope: JSONValue = .object(["type": .string("page"), "page_id": .string(page.id)])
        var args: [String: JSONValue] = ["profile": .string(profile), "scope": scope]
        if !proof, !layout.outputIntent.isEmpty { args["output_intent"] = .string(layout.outputIntent) }
        let report: JSONValue = try session.call("page.preflight.run", .object(args))
        guard report["revision"] == .integer(Int64(clamping: session.revision)),
              report["request"]?["profile"] == .string(profile), report["request"]?["scope"] == scope,
              (report["request"]?["output_intent"] ?? .null) == (args["output_intent"] ?? .null),
              let findings = report["findings"]?.arrayValue,
              session.monitor.currentRevision() == session.revision else {
            throw Block("The page, profile or revision changed during review. Run preflight again.")
        }

        let errors = findings.filter { $0["severity"] == .string("error") }
        let warnings = findings.filter { $0["severity"] == .string("warning") }
        let notes = findings.filter { $0["severity"] == .string("note") }
        let label = proof ? "Proof" : "PDF/X-4"
        var lines = ["\(label) · page \(page.id) · revision \(session.revision)",
                     "\(errors.count) blockers, \(warnings.count) warnings, \(notes.count) notes"]
        for finding in (errors + warnings + notes).prefix(12) { lines.append(describe(finding)) }
        if findings.count > 12 { lines.append("Review all \(findings.count) findings in Layout → Preflight.") }
        if !checks.isEmpty {
            lines.append("Layout checks")
            lines += checks.prefix(8)
            if checks.count > 8 { lines.append("Inspect remaining artwork in Layout.") }
        }
        lines.append("Before print, visually check label spacing, hierarchy, colours, trim and local credit text. Resolve blockers, review warnings in Layout and rerun after every edit. Preflight cannot certify PDF/X.")
        return Self(page: page, frameIDs: frames.map(\.node.id), errors: errors.count, message: lines.joined(separator: "\n"))
    }

    private static func visibleArt(_ items: [Art]) -> [Art] {
        let byID = Dictionary(uniqueKeysWithValues: items.map { ($0.node.id, $0) })
        return items.filter { item in
            var current = item
            while current.node.visible {
                guard let parentID = current.parentId else { return true }
                guard let parent = byID[parentID] else { return false }
                current = parent
            }
            return false
        }
    }

    private struct Layer: Decodable {
        let id, kind: String
        let minScale, maxScale: Double?
    }

    private struct Overrides: Decodable {
        let artId: String
        let layers: [PageComposition.Target.Layer]
    }

    private static func reviewLayout(_ page: PageComposition.Page, _ visible: [Art], _ frames: [Art],
                                     _ session: inout Session) throws -> [String] {
        var checks: [String] = []
        let layers: [Layer] = frames.isEmpty ? [] : try session.call("layer.tree.list")
        let terrain = layers.filter { $0.kind == "terrain" }
        let crs: String? = terrain.isEmpty ? nil : try session.call("projection.crs.get")
        var checked = Set<String>()
        for frame in frames {
            guard session.monitor.remainingWorkflowCalls > 2 else {
                checks.append("Remaining frame scales and terrain are unverified.")
                break
            }
            let args: JSONValue = .object(["art_id": .string(frame.node.id)])
            let detail: PageComposition.Frame = try session.call("art.frame.get", args)
            guard detail.pageId == page.id, detail.node.id == frame.node.id else { throw Block("Frame changed.") }
            let scale = detail.scaleDenominator
            checks.append("Frame \(frame.node.id) · 1:\(scale.formatted(.number.precision(.fractionLength(0...1))))")
            guard let crs else { continue }
            let overrides: Overrides = try session.call("art.frame_override.list", args)
            guard overrides.artId == frame.node.id else { throw Block("Frame visibility changed.") }
            var hidden: Int?
            for row in overrides.layers {
                if let hidden, row.depth > hidden { continue }
                let layer = layers.first { $0.id == row.layerId }
                let drawn = row.frameVisible && scale >= (layer?.minScale ?? 0) && scale <= (layer?.maxScale ?? .infinity)
                hidden = drawn ? nil : row.depth
                guard drawn, row.kind == "terrain" else { continue }
                if crs != detail.crs {
                    checks.append("Terrain \(row.layerId) omitted in frame \(frame.node.id). Match the frame and map CRS.")
                } else if checked.insert(row.layerId).inserted {
                    guard session.monitor.remainingWorkflowCalls > 1 else {
                        checks.append("Terrain \(row.layerId) unverified.")
                        continue
                    }
                    let result: JSONValue = try session.call("terrain.layer.check", .object(["layer_id": .string(row.layerId)]))
                    let validation = result.arrayValue?.isEmpty == true ? "Settings valid." : "Check terrain diagnostics."
                    checks.append("Terrain \(row.layerId) · \(validation) Source files and rendered coverage remain unverified.")
                }
            }
        }
        for item in visible {
            let box = item.boundsPt
            if box.count != 4 || box[0] < 0 || box[1] < 0 || box[2] > page.sizePt[0] || box[3] > page.sizePt[1] {
                checks.append("Check \(item.node.id) against trim. Confirm intended bleed or reposition.")
            }
            guard item.node.kind.type == "legend" else { continue }
            guard session.monitor.remainingWorkflowCalls > 1 else {
                checks.append("Legend \(item.node.id) fit unverified.")
                continue
            }
            let legend: JSONValue = try session.call("page.legend.get", .object(["art_id": .string(item.node.id)]))
            if legend["overflow"]?.arrayValue?.isEmpty != true || legend["entries"]?.arrayValue?.isEmpty != false ||
                !(legend["warning"] ?? .null).isNull {
                checks.append("Check legend \(item.node.id) for overflow, missing entries or a broken frame link.")
            }
        }
        return checks
    }

    static func describe(_ finding: JSONValue) -> String {
        let target = finding["target"]
        let id = target?["art_id"] ?? target?["page_id"] ?? target?["document_id"]
        let severity = finding["severity"]?.stringValue == "error" ? "Blocker" : finding["severity"]?.stringValue?.capitalized ?? "Review"
        let code = finding["code"]?.stringValue ?? "Unknown"
        let evidence = finding["evidence"] ?? .null
        let reason = evidence["reason"]?.stringValue
        let fix: String
        switch code {
        case "TXT-01": fix = "Overset text. Expand the text box."
        case "FONT-01": fix = "Check font substitution and use an available font."
        case "BLEED-01": fix = "Check bleed where artwork meets trim."
        case "IMG-02":
            let ppi = evidence["effective_ppi"]?.arrayValue?.compactMap(\.doubleValue).min()?.formatted() ?? "unknown"
            fix = "Low image resolution (\(ppi) ppi). Reduce print size or replace the image."
        case "CLR-01":
            fix = reason == "output_intent" ? "Choose a valid press ICC profile." : "Review spot ink and output intent."
        case "ASSET-01": fix = "Check the source and repair missing or changed artwork."
        case "LABEL-01":
            if reason == "map_data_unavailable" { fix = "Map data unavailable. Label placement remains unverified." }
            else {
                let clipped = evidence["clipped"]?.jsonText ?? "?"
                let unplaced = evidence["unplaced"]?.jsonText ?? "?"
                let examples = evidence["examples"]?.arrayValue?.prefix(3).compactMap { $0["id"]?.stringValue }.joined(separator: ", ") ?? ""
                fix = "\(clipped) clipped, \(unplaced) unplaced labels. Review frame placement and obstacles. \(examples)"
            }
        case "ATTR-01":
            if reason == "uncovered_frame" { fix = "Missing credit. Verify source terms and add attribution." }
            else if evidence["stale"] == .bool(true) { fix = "Update stale credits." }
            else if evidence["ink_box_fully_visible"] == .bool(false) { fix = "Move clipped credits inside trim." }
            else { fix = "Check source notices and attribution." }
        case "FX-01": fix = "Check rasterized effects at print size."
        default: fix = "Inspect the evidence in Layout."
        }
        return "\(severity) · \(code) · \(id?.stringValue ?? "document") · \(fix)"
    }
}
