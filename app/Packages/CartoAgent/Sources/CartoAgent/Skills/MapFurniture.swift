// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension PageComposition {
    /// Use the host's actual selection, never a name from a prompt or an
    /// arbitrary first match. A detached selection cannot pick between frames.
    struct Target: Sendable {
        let page: Page
        let items: [Art]
        let frame: Frame
        let layers: [Layer]
        private let selection: Selection

        struct Layer: Decodable, Sendable {
            let layerId, name, kind: String
            let frameVisible: Bool
            let frameLabels: Bool?
            let depth: Int
        }
        private struct Selection: Decodable {
            let stale: [JSONValue]?
            let selectedArtIds: [String]
            let activePageId: String?
            let revision: UInt64?
        }
        private struct Overrides: Decodable {
            let artId: String
            let layers: [Layer]
        }

        static func read(_ session: inout Dispatch, forProof layout: LayoutTarget? = nil) throws -> Self {
            guard let target = try readIfFramed(&session, forProof: layout) else {
                throw Block("Select one map frame in Layout. If needed, set up a page first.")
            }
            return target
        }

        static func readIfFramed(_ session: inout Dispatch, forProof layout: LayoutTarget? = nil) throws -> Self? {
            let selection: Selection = try session.call("host.selection.get")
            let pages: [Page] = try session.call("page.tree.list")
            let items: [Art] = try session.call("art.tree.list")
            guard items.contains(where: { $0.node.kind.type == "frame" }) else { return nil }
            if layout != nil {
                guard selection.stale?.isEmpty == true,
                      selection.activePageId == nil || selection.revision == session.revision else {
                    throw Block("Select the current frame again in Layout.")
                }
            }
            let candidates = items.filter {
                $0.node.kind.type == "frame" && (selection.activePageId == nil || selection.activePageId == $0.pageId)
                && (selection.selectedArtIds.isEmpty || selection.selectedArtIds == [$0.node.id])
                && (layout?.pageID == nil || layout?.pageID == $0.pageId)
            }
            guard candidates.count == 1, let selected = candidates.first,
                  let page = pages.first(where: { $0.id == selected.pageId }), page.sizePt.count == 2,
                  selection.selectedArtIds.isEmpty || selection.revision == session.revision else {
                throw Block("Select one map frame in Layout and attach the selection. If needed, set up a page first.")
            }
            let id = selected.node.id
            let args: JSONValue = .object(["art_id": .string(id)])
            let frame: Frame = try session.call("art.frame.get", args)
            guard frame.pageId == page.id, frame.node.id == id, frame.node.visible,
                  selected.parentId == nil, frame.scaleDenominator > 0 else {
                throw Block("Choose a visible top-level map frame with a resolved scale.")
            }
            let overrides: Overrides = try session.call("art.frame_override.list", args)
            guard overrides.artId == id else { throw Block("The frame identity changed.") }
            var visible: [Layer] = []
            var hiddenDepth: Int?
            for layer in overrides.layers {
                if let hiddenDepth, layer.depth > hiddenDepth { continue }
                hiddenDepth = layer.frameVisible ? nil : layer.depth
                if layer.frameVisible, layer.kind != "group" { visible.append(layer) }
            }
            return Self(page: page, items: items.filter { $0.pageId == page.id }, frame: frame,
                        layers: visible, selection: selection)
        }

        /// Changing or clearing the Layout selection does not advance the project revision.
        func verifySelection(_ session: inout Dispatch) throws {
            let current: Selection = try session.call("host.selection.get")
            guard current.selectedArtIds == selection.selectedArtIds,
                  current.activePageId == selection.activePageId,
                  selection.stale?.isEmpty == true, current.stale?.isEmpty == true,
                  current.selectedArtIds.isEmpty && current.activePageId == nil ||
                    (selection.revision == session.revision && current.revision == session.revision) else {
                throw Block("The selected page or frame changed. Review again.")
            }
        }

        func verify(_ session: inout Dispatch) throws {
            let check: Frame = try session.call("art.frame.get", .object(["art_id": .string(frame.node.id)]))
            guard check.pageId == page.id, check.node.id == frame.node.id, check.crs == frame.crs,
                  check.scaleDenominator == frame.scaleDenominator, check.extent == frame.extent,
                  check.rotationDeg == frame.rotationDeg, session.monitor.currentRevision() == session.revision else {
                throw Block("The target frame changed during verification.")
            }
        }

        func clear(_ area: [Double]) -> Bool {
            items.allSatisfy { item in
                let box = item.boundsPt
                return box.count == 4 && (box[2] <= area[0] || box[0] >= area[2] || box[3] <= area[1] || box[1] >= area[3])
            }
        }
    }
}

/// Place a short title and a single row of native swatches above the frame
/// and a linked metric bar below. The map, its scale and its styles never move.
struct MapFurniture: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Art = PageComposition.Art
    typealias Block = PageComposition.Block
    typealias Status = PageComposition.Status
    static let confirm = "Add furniture"

    static func addKey(_ text: String) -> Bool {
        let pattern = #"^(?:(?:can|could|would) you )?(?:please )?(?:add|place|put) (?:a |the )?(?:new )?(?:linked )?(?:key|legend)(?: (?:on|to|for) (?:this|the|my|the selected) (?:map |page )?frame)?[.!?]?$"#
        return text.range(of: pattern, options: .regularExpression) != nil
    }

    static func matches(_ text: String) -> Bool {
        let list = #"(?:(?:a |the )?title,? (?:a |the )?(?:linked )?legend,? and (?:a )?(?:km|kilometre|kilometer|metric) scale(?: bar)?)"#
        let pattern = #"^(?:(?:can|could|would) you )?(?:please )?(?:add|place|put) "# + list
            + #"(?: (?:on|to|for) (?:this|the|my|the selected) (?:map |page )?frame)?[.!?]?$"#
        return text.range(of: pattern, options: .regularExpression) != nil
    }

    private struct Style: Decodable {
        struct Rule: Decodable { let name: String }
        let rules: [Rule]
    }
    private struct Mapping: Sendable {
        let rules: [String]
        let label: String?
    }
    private let target: PageComposition.Target
    private let mappings: [String: Mapping]
    private let existingTitle, legend, bar: Art?
    private let legendOnly: Bool
    private var title: String?
    private var width: Double { target.page.sizePt[0] }
    private var height: Double { target.page.sizePt[1] }
    private var titleBox: [Double] { [20, 1, width * 0.48, 27] }
    private var legendBox: [Double] { [width * 0.5, 1, width - 16, 27] }
    private var barBox: [Double] { [16, height - 27, 218, height - 1] }
    private var frameID: String { target.frame.node.id }
    private var pageID: String { target.page.id }
    private var labels: [String] { mappings.values.compactMap(\.label).sorted() }

    static func inspect(session: inout Session, legendOnly: Bool = false) throws -> Status {
        let target = try PageComposition.Target.read(&session)
        guard !target.frame.node.locked else { throw Block("The frame is locked. Its artwork was preserved.") }
        func one(_ type: String) throws -> Art? {
            let matches = target.items.filter {
                guard $0.node.kind.type == type else { return false }
                if type == "text" {
                    return ["title", "map title", "page title"].contains($0.node.name.lowercased())
                }
                return $0.node.kind.frame == .string(target.frame.node.id)
            }
            guard matches.count <= 1, matches.allSatisfy({ $0.node.visible && $0.parentId == nil }) else {
                throw Block("Resolve multiple, hidden or grouped \(type) items before adding furniture.")
            }
            return matches.first
        }
        let existing = legendOnly ? nil : try one("text")
        let legend = try one("legend")
        let bar = legendOnly ? nil : try one("scale_bar")
        var mappings: [String: Mapping] = [:]
        for layer in target.layers where layer.kind == "vector" {
            let style: Style = try session.call("layer.style.get", .object(["layer_id": .string(layer.layerId)]))
            let names = style.rules.map(\.name)
            let useLayerName = names == ["default"] && layer.name != "default"
            mappings[layer.layerId] = Mapping(rules: names, label: useLayerName ? layer.name : nil)
        }
        guard !mappings.isEmpty || target.layers.contains(where: { $0.kind == "raster" }) else {
            throw Block("No visible symbols to list. Choose a frame with mapped layers.")
        }
        let plan = Self(target: target, mappings: mappings, existingTitle: existing, legend: legend, bar: bar, legendOnly: legendOnly)
        if let existing { try plan.verifyTitle(existing, session: &session) }
        if let legend { try plan.verifyLegend(legend, session: &session) }
        if let bar { try plan.verifyBar(bar, session: &session) }
        if legend != nil && (legendOnly || existing != nil && bar != nil) { return try plan.finish(&session, reused: true) }

        guard plan.width >= 420, plan.height >= 200,
              legendOnly || existing != nil || target.clear(plan.titleBox),
              legend != nil || target.clear(plan.legendBox),
              legendOnly || bar != nil || target.clear(plan.barBox) else {
            throw Block("The page needs free header and footer space. Move overlapping artwork or place furniture manually.")
        }
        let ruleCount = mappings.values.reduce(0) { $0 + $1.rules.count }
        let rasterCount = target.layers.filter { $0.kind == "raster" }.count
        guard legend != nil || (ruleCount + rasterCount <= 6 && plan.labels.allSatisfy(Self.safeLabel)) else {
            throw Block("A compact row cannot safely label those symbols. Choose more space and columns in Layout.")
        }
        return plan.review(session)
    }

    private static func safeLabel(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && value.count <= 32
            && !value.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
    }

    private func review(_ session: Session) -> Status {
        let scale = target.frame.scaleDenominator.formatted(.number.precision(.fractionLength(0)))
        let targetText = "Frame \(frameID), 1∶\(scale)."
        let question: PendingQuestion
        if !legendOnly && existingTitle == nil && title == nil {
            question = PendingQuestion(question: "\(targetText) What short page title should readers see? Type one line, up to 32 characters, then review the additions.", options: [PageComposition.cancel])
        } else {
            var changes: [String] = []
            if let title { changes.append("Title “\(title)” in the header") }
            if legend == nil {
                let note = labels.isEmpty ? "" : " (use layer names for \(labels.count) default labels)"
                changes.append("Linked legend of visible symbols in the header" + note)
            }
            if !legendOnly && bar == nil { changes.append("Metric scale at the frame centre in the footer") }
            let prompt = "\(targetText) Keep existing items and add these?\n" + changes.joined(separator: "\n")
            question = PendingQuestion(question: prompt, options: [Self.confirm, PageComposition.cancel])
        }
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision,
                             pageID: pageID, question: question, furniture: self))
    }

    func answer(_ reply: String, session: inout Session) throws -> Status {
        if !legendOnly && existingTitle == nil && title == nil {
            guard Self.safeLabel(reply), reply != Self.confirm else { throw Block("Supply a short, single-line title.") }
            var plan = self
            plan.title = reply
            return plan.review(session)
        }
        guard reply == Self.confirm else { return .cancelled }
        let additions = legendOnly ? 1 : [existingTitle, legend, bar].filter { $0 == nil }.count
        let overrides = legend == nil && !labels.isEmpty ? labels.count + 1 : 0
        guard session.monitor.remainingWorkflowCalls >= additions * 2 + overrides + 1 else {
            throw Block("Too many operations for one verified edit. Add these items in Layout.")
        }
        if legend == nil {
            let item: Art = try session.add("page.legend.add", .object([
                "page_id": .string(pageID), "frame": .string(frameID), "name": .string("Map legend"),
                "at_pt": .array([.number(legendBox[0]), .integer(9)]), "columns": .integer(6),
                "entries_policy": .string("visible_in_frame"), "max_height_pt": .integer(16)
            ]))
            if !labels.isEmpty { try labelDefaults(item, session: &session) }
            try verifyLegend(item, session: &session)
        }
        if !legendOnly && bar == nil {
            let item: Art = try session.add("page.scale_bar.add", .object([
                "page_id": .string(pageID), "frame": .string(frameID), "name": .string("Map scale"),
                "at_pt": .array([.integer(28), .number(height - 26)]), "units": .string("metric"),
                "segments": .integer(2), "show_note": .bool(true)
            ]))
            try verifyBar(item, session: &session)
        }
        if let title {
            let item: Art = try session.add("art.text.add", .object([
                "page_id": .string(pageID), "name": .string("Map title"), "content": .string(title),
                "at_pt": .array([.integer(28), .integer(20)]),
                "font": .object(["family": .string("Helvetica"), "size_pt": .integer(15), "weight": .integer(700)])
            ]))
            guard item.node.kind.content == title else { throw Block("Check the new title text.") }
            try verifyTitle(item, session: &session)
        }
        return try finish(&session, reused: false)
    }

    private func artID(_ item: Art) -> JSONValue { .object(["art_id": .string(item.node.id)]) }

    private func fits(_ box: [Double], in area: [Double]?) -> Bool {
        let bounds = area ?? [0, 0, width, height]
        return box.count == 4 && box[0] >= bounds[0] && box[1] >= bounds[1]
            && box[2] <= bounds[2] && box[3] <= bounds[3] && box[2] > box[0] && box[3] > box[1]
    }

    /// Only label the new legend's sole "default" rules. A second invocation
    /// never calls apply, including for a hand-restored "default" label.
    private func labelDefaults(_ item: Art, session: inout Session) throws {
        let rows: JSONValue = try session.call("page.legend_override.list", artID(item))
        guard rows["revision"] == .integer(Int64(session.revision)),
              let entries = rows["entries"]?.arrayValue, rows["orphans"]?.objectValue?.isEmpty == true else {
            throw Block("Review the new legend entries.")
        }
        for row in entries {
            guard let id = row["entry_id"], let layer = id["layer_id"]?.stringValue,
                  let name = mappings[layer]?.label else { continue }
            guard id["rule_name"] == .string("default"), id["rule_index"] == .integer(0),
                  row["override_id"]?.stringValue == nil else { throw Block("The legend source changed.") }
            let changed: Bool = try session.add("page.legend_override.apply", .object([
                "art_id": .string(item.node.id), "expected_revision": .integer(Int64(session.revision)),
                "action": .object(["op": .string("set"), "entry_id": id, "label": .string(name)])
            ]))
            guard changed else { throw Block("Check the default labels in Layout.") }
        }
    }

    private func verifyLegend(_ item: Art, session: inout Session) throws {
        struct Record: Decodable {
            struct Entry: Decodable {
                struct ID: Decodable { let layerId, ruleName: String; let ruleIndex: Int }
                let id: ID
                let label, sampleKind: String
            }
            let node: Art.Node
            let pageId, frameId: String
            let boundsPt: [Double]
            let entries: [Entry]?
            let entryCount: Int?
            let overflow, diagnostics: [JSONValue]?
            let warning: String?
        }
        let result: Record = try session.call("page.legend.get", artID(item))
        guard result.pageId == pageID, result.node.id == item.node.id, result.frameId == frameID,
              result.warning == nil else { throw Block("Repair the legend frame link.") }
        guard result.overflow?.isEmpty == true, let entries = result.entries, !entries.isEmpty,
              entries.count == result.entryCount, fits(result.boundsPt, in: legend == nil ? legendBox : nil) else {
            throw Block("The legend is empty or overflows. Review column widths, height and position.")
        }
        guard result.diagnostics?.isEmpty == true else {
            throw Block("The legend reports symbol differences. Review the legend diagnostics before continuing.")
        }
        for entry in entries {
            let id = entry.id
            if let mapping = mappings[id.layerId] {
                guard mapping.rules.indices.contains(id.ruleIndex), mapping.rules[id.ruleIndex] == id.ruleName,
                      ["fill", "line", "marker", "ramp"].contains(entry.sampleKind),
                      legend != nil || mapping.label == nil || entry.label == mapping.label else {
                    throw Block("A swatch or label no longer matches its symbol mapping.")
                }
            } else if entry.sampleKind != "ramp" || !target.layers.contains(where: { $0.layerId == id.layerId && $0.kind == "raster" }) {
                throw Block("A swatch does not belong to a visible layer in this frame.")
            }
        }
        if legend != nil {
            let rows: JSONValue = try session.call("page.legend_override.list", artID(item))
            guard rows["orphans"]?.objectValue?.isEmpty == true else {
                throw Block("Reconcile orphaned manual legend entries first.")
            }
        }
    }

    private func verifyBar(_ item: Art, session: inout Session) throws {
        struct Record: Decodable {
            let node: Art.Node
            let pageId, frameId: String
            let crs, unit, warning: String?
            let groundLengthM, lengthPt: Double?
            let boundsPt: [Double]
        }
        let result: Record = try session.call("page.scale_bar.get", artID(item))
        guard result.pageId == pageID, result.frameId == frameID, result.node.id == item.node.id,
              result.crs == target.frame.crs, result.warning == nil, (result.groundLengthM ?? 0) > 0,
              (result.lengthPt ?? 0) > 0, fits(result.boundsPt, in: bar == nil ? barBox : nil) else {
            throw Block("Review the scale bar measurement, link and position.")
        }
        guard result.node.kind.units == "metric", result.unit == "km" else {
            throw Block("The scale is not in kilometres at this length. Check the frame scale and bar units manually.")
        }
    }

    private func verifyTitle(_ item: Art, session: inout Session) throws {
        struct Layout: Decodable {
            let pageBoundsPt: [Double]?
            let overset: Bool
            let visibleGlyphCount: Int
        }
        let layout: Layout = try session.call("art.text_layout.get", artID(item))
        guard item.pageId == pageID, !layout.overset, layout.visibleGlyphCount > 0,
              let bounds = layout.pageBoundsPt, fits(bounds, in: existingTitle == nil ? titleBox : nil) else {
            throw Block("The title does not fit. Check text size and overset in Layout.")
        }
    }

    private func finish(_ session: inout Session, reused: Bool) throws -> Status {
        try target.verify(&session)
        let verb = reused ? "Reused" : "Verified"
        if legendOnly { return .done("\(verb) the linked legend for frame \(frameID). Check the key in a page proof.") }
        let orientation = target.frame.rotationDeg == 0 ? "" : " The frame is rotated. Check orientation in Layout."
        return .done("\(verb) the page title, linked legend and kilometre scale for frame \(frameID). Scale is measured at the frame centre. Check the page proof for readability.\(orientation)")
    }
}
