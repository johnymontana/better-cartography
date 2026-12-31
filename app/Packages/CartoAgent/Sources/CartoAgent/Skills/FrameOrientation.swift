// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A page inspection or one reviewed edit. The host supplies the identities,
/// coordinate units, full replacement array and revision. Model output cannot.
struct FrameOrientation: Sendable {
    typealias Session = PageComposition.Dispatch
    typealias Status = PageComposition.Status
    typealias Block = PageComposition.Block

    enum Request: Equatable, Sendable {
        case check, graticule, kilometre, arrow(grid: Bool)

        init?(_ text: String) {
            let target = #"(?: (?:to|on|for|of|in) (?:this |my |the )?(?:selected )?(?:rotated )?(?:hiking |map )?(?:sheet|frame|map|page))?"#
            func matches(_ pattern: String) -> Bool {
                let full = #"^(?:(?:could|can|would) you )?(?:please )?(?:"# + pattern + #")[?!.]?$"#
                return text.range(of: full, options: .regularExpression) != nil
            }
            let add = #"(?:add|put|place|draw) (?:a |an |the )?"#
            if matches(add + #"(?:one[- ]kilomet(?:re|er)|1 ?km|1[- ]kilomet(?:re|er)|1000 ?m)(?: projected)? grid"# + target + #"(?:[.?] which way is north)?"#) {
                self = .kilometre
            } else if matches(add + #"(?:wgs ?84 )?graticule"# + target) {
                self = .graticule
            } else if matches(add + #"(?:linked )?(?:true |grid )?north arrow"# + target) {
                self = .arrow(grid: text.contains("grid north"))
            } else if matches(#"(?:which way is (?:true |grid )?north|where is north|check (?:the |my )?(?:frame orientation|grid and north|grid spacing|north arrow|scale bar and north)|compare (?:a |the )?graticule (?:and|with) (?:a |the )?projected grid)"# + target) {
                self = .check
            } else { return nil }
        }
    }

    struct Grids {
        let rows: [JSONValue]
        let metres, north, convergence: Double?

        init(_ value: JSONValue, frame: PageComposition.Frame) throws {
            guard value["art_id"] == .string(frame.node.id), value["crs"] == .string(frame.crs),
                  let rows = value["grids"]?.arrayValue, rows.count <= 8 else {
                throw Block("Cannot match the grid list to this frame.")
            }
            self.rows = rows
            metres = value["metres_per_unit"]?.doubleValue
            north = value["grid_north_deg"]?.doubleValue
            convergence = value["centre_convergence_deg"]?.doubleValue
        }

        // Preserve nested paint and label keys verbatim. Derived readback
        // fields (e.g. suppressed_labels) are invalid as configuration.
        func specifications() throws -> [JSONValue] {
            try rows.enumerated().map { index, row in
                guard row["index"]?.doubleValue == Double(index), let kind = row["kind"],
                      let interval = row["interval"], let style = row["style"] else {
                    throw Block("An existing grid cannot be preserved.")
                }
                var spec = ["kind": kind, "interval": interval, "style": style]
                spec["labels"] = row["labels"]
                return .object(spec)
            }
        }

        func report() -> String {
            var parts = ["Graticules show WGS 84 degrees. A projected grid shows distances in its CRS."]
            if let north {
                parts.append("Grid north \(angle(north)) clockwise from page up.")
                if let convergence {
                    parts.append("True north \(angle(north - convergence)) at frame centre, convergence \(format(convergence))°.")
                } else { parts.append("True north could not be measured here.") }
            } else { parts.append("North could not be measured.") }
            parts.append("Magnetic north is unavailable.")
            if rows.isEmpty { parts.append("No grid on this frame.") }
            for (i, row) in rows.enumerated() {
                let interval = row["resolved_interval"]?.doubleValue.map(format) ?? "unresolved"
                let unit = row["unit"]?.stringValue ?? "unknown"
                let lines = Int(row["line_count"]?.doubleValue ?? 0)
                let suppressed = Int(row["suppressed_labels"]?.doubleValue ?? 0)
                let gaps = row["untransformable"]?.arrayValue?.count ?? 0
                let warnings = row["warnings"]?.arrayValue?.count ?? 0
                parts.append("Grid \(i + 1) · interval \(interval) (\(unit)), \(lines) lines, \(suppressed) suppressed labels, \(gaps) unprojectable parts, \(warnings) warnings.")
            }
            return parts.joined(separator: "\n")
        }
    }

    private let target: PageComposition.Target
    private let operation: String
    private let arguments: JSONValue
    private let confirm: String

    private static func format(_ value: Double) -> String {
        value.formatted(.number.precision(.fractionLength(0...3)))
    }

    private static func angle(_ value: Double) -> String {
        let degrees = value.truncatingRemainder(dividingBy: 360)
        return format(degrees < 0 ? degrees + 360 : degrees) + "°"
    }

    private static func read(_ target: PageComposition.Target, _ session: inout Session) throws -> Grids {
        let value: JSONValue = try session.call("page.frame_grid.list", .object(["art_id": .string(target.frame.node.id)]))
        return try Grids(value, frame: target.frame)
    }

    private static func furniture(_ target: PageComposition.Target, _ session: inout Session) throws -> [String] {
        var details: [String] = []
        for kind in ["scale_bar", "north_arrow"] {
            let items = target.items.filter { $0.node.kind.type == kind && $0.node.kind.frame == .string(target.frame.node.id) }
            guard items.count <= 1 else { throw Block("Review multiple linked items in Layout.") }
            guard let item = items.first else {
                if kind == "scale_bar" { details.append("No linked scale bar. Scale variation was not verified.") }
                continue
            }
            let record: JSONValue = try session.call("page.\(kind).get", .object(["art_id": .string(item.node.id)]))
            guard record["frame_id"] == .string(target.frame.node.id), record["page_id"] == .string(target.page.id),
                  item.parentId == nil, item.node.visible else {
                throw Block("Inspect hidden, grouped or detached furniture in Layout.")
            }
            if record["warning"]?.stringValue != nil {
                details.append("Linked \(kind == "scale_bar" ? "scale" : "arrow") has a measurement warning. Check Layout.")
            } else if kind == "scale_bar", let unit = record["unit"]?.stringValue, let varies = record["scale_varies"]?.boolValue {
                details.append("Scale bar in \(unit). " + (varies ? "Scale varies across the frame." : "No significant scale variation reported."))
            } else if let mode = record["mode"]?.stringValue, let grid = record["grid_north_deg"]?.doubleValue,
                      let actual = record["true_north_deg"]?.doubleValue {
                details.append("Linked arrow · \(mode) north. At its reference, grid \(angle(grid)), true \(angle(actual)).")
            } else { details.append("Linked measurement unavailable. Check Layout.") }
        }
        return details
    }

    static func inspect(_ request: Request, layout: LayoutTarget, session: inout Session) throws -> Status {
        let target = try PageComposition.Target.read(&session)
        guard layout.pageID == nil || layout.pageID == target.page.id else {
            throw Block("Choose the active page’s frame in Layout.")
        }
        let frame = target.frame
        let grids = try read(target, &session)
        let context = try furniture(target, &session)
        let report = (["Frame \(frame.node.id) · \(frame.crs) · 1∶\(format(frame.scaleDenominator))", grids.report()] + context).joined(separator: "\n")
        try target.verify(&session)
        guard request != .check else { return .done(report) }
        guard !frame.node.locked else { throw Block("The selected frame is locked.") }
        let plan: Self
        let change: String
        switch request {
        case .check: return .done(report)
        case .kilometre, .graticule:
            let projected = request == .kilometre
            let type = projected ? "projected" : "graticule"
            guard !grids.rows.contains(where: { $0["kind"]?["type"] == .string(type) }) else {
                return .done(report + "\nThis kind of grid already exists. Review its interval in Layout. Nothing added.")
            }
            guard grids.rows.count < 8 else { throw Block("This frame already has eight grids.") }
            var spec: [String: JSONValue] = ["kind": .object(["type": .string(type)])]
            if projected {
                guard let metres = grids.metres, metres > 0 else {
                    throw Block("A kilometre interval requires a projected grid. Choose its projected CRS in Layout or use a graticule.")
                }
                let interval = 1000 / metres
                guard interval.isFinite, interval > 0 else { throw Block("Cannot convert this grid interval.") }
                spec["interval"] = .object(["value": .number(interval)])
            }
            let labels: JSONValue = .object([
                "sides": .array([.string("bottom"), .string("left")]), "format": .string(projected ? "metres" : "decimal_degrees"),
                "precision": .integer(projected ? 0 : 2), "inside": .bool(true), "offset_pt": .integer(3),
                "font": .object(["family": .string("Helvetica"), "size_pt": .integer(8), "weight": .integer(400), "italic": .bool(false)]),
                "color": .string("#303030")
            ])
            if !projected || grids.metres == 1 { spec["labels"] = labels }
            let array = try grids.specifications() + [.object(spec)]
            let args: JSONValue = .object(["art_id": .string(frame.node.id), "grids": .array(array)])
            plan = Self(target: target, operation: "page.frame_grid.set", arguments: args, confirm: "Add grid")
            let label = spec["labels"] == nil ? "Without edge labels in non-metre units." : "Inside labels on the left and bottom."
            change = "Keep all \(grids.rows.count) existing grids and add " +
                (projected ? "a 1 km projected grid." : "a WGS 84 graticule at automatic spacing.") +
                " \(label) Check label collisions on the proof."
        case .arrow(let grid):
            guard !target.items.contains(where: { $0.node.kind.type == "north_arrow" && $0.node.kind.frame == .string(frame.node.id) }) else {
                return .done(report + "\nAdjust the existing linked arrow in Layout. Nothing added.")
            }
            guard grids.north != nil, grids.convergence != nil else { throw Block("North cannot be measured at the frame centre.") }
            let width = target.page.sizePt[0]
            let x = width - 30.0
            guard x >= 4, target.page.sizePt[1] > 32, target.clear([x - 2, 2, width - 2, 32]) else {
                throw Block("No clear space at the upper right. Position the arrow in Layout.")
            }
            let args: JSONValue = .object([
                "page_id": .string(target.page.id), "frame": .string(frame.node.id),
                "mode": .string(grid ? "grid" : "true"), "size_pt": .integer(24),
                "at_pt": .array([.number(x), .integer(5)])
            ])
            plan = Self(target: target, operation: "page.north_arrow.add", arguments: args, confirm: "Add arrow")
            change = "Add a 24 pt linked \(grid ? "grid" : "true") north arrow at the upper right? Reference at frame centre. Check trim clearance."
        }
        let question = PendingQuestion(question: report + "\n" + change, options: [plan.confirm, PageComposition.cancel])
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision, pageID: target.page.id,
                             question: question, orientation: plan))
    }

    func answer(_ reply: String, session: inout Session) throws -> Status {
        guard reply == confirm else { return .cancelled }
        guard session.monitor.remainingWorkflowCalls >= (operation == "page.frame_grid.set" ? 6 : 5) else {
            throw Block("Not enough calls to apply and verify this change.")
        }
        let selection: JSONValue = try session.call("host.selection.get")
        guard let ids = selection["selected_art_ids"]?.arrayValue,
              ids.isEmpty || ids == [.string(target.frame.node.id)],
              selection["active_page_id"]?.stringValue.map({ $0 == target.page.id }) ?? true else {
            throw Block("The selected page or frame changed. Review again.")
        }
        try target.verify(&session)
        if operation == "page.frame_grid.set" {
            let old = try Self.read(target, &session)
            let expected = try old.specifications()
            guard let specs = arguments["grids"]?.arrayValue, specs.count == expected.count + 1,
                  specs.dropLast().elementsEqual(expected) else { throw Block("Review the changed grid list.") }
            let added: Bool = try session.add(operation, arguments)
            let new = try Self.read(target, &session)
            let actual = try new.specifications()
            guard added, actual.count == specs.count, actual.dropLast().elementsEqual(expected),
                  let last = actual.last, let addition = specs.last?.objectValue,
                  addition.allSatisfy({ last[$0.key]?.jsonText == $0.value.jsonText }) else { throw Block("Inspect the resulting grid configuration.") }
            try target.verify(&session)
            return .done("Added one grid. Check collisions and legibility at print size.\n" + new.report())
        }
        let added: JSONValue = try session.add(operation, arguments)
        guard let id = added["node"]?["id"] else { throw Block("Verify the arrow in Layout.") }
        let arrow: JSONValue = try session.call("page.north_arrow.get", .object(["art_id": id]))
        guard arrow["frame_id"] == .string(target.frame.node.id), arrow["page_id"] == .string(target.page.id),
              arrow["mode"] == arguments["mode"], let drawn = arrow["drawn_deg"]?.doubleValue else {
            throw Block("Verify the linked arrow in Layout.")
        }
        try target.verify(&session)
        return .done("Added the linked arrow. Its drawing angle is \(Self.angle(drawn)). Inspect the proof at trim size.")
    }
}
