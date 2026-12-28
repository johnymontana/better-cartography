// Better Cartography — proprietary, see app/LICENSE.
import Foundation

enum MapDiagnostics {
    typealias Session = MapCheck.Session
    typealias Result = MapCheck.Result
    typealias Block = MapCheck.Block
    static let extend = "Extend visible range"
    static let keep = "Keep unchanged"

    static func target(_ goal: String) -> String? {
        let text = SkillDiscovery.intent(goal)
        let label = ["label", "labels", "name", "names", "town", "this town", "place", "this place"]
        let pattern = #"^(?:where did (.+?) go|why (?:is|are) (.+?) (?:missing|hidden|invisible|not visible|not showing)|why (?:did|has|have) (.+?) disappear|why (?:can’t|can't|cannot) i see (.+?))[.!?]?$"#
        guard let match = (try? NSRegularExpression(pattern: pattern))?.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let named = (1..<match.numberOfRanges).compactMap({ Range(match.range(at: $0), in: text) }).first else { return nil }
        let request = String(text[named]).replacingOccurrences(of: #"^(the|my|these) "#, with: "", options: .regularExpression)
        let words = request.split(separator: " ").map(String.init)
        guard !words.contains(where: ["labels", "names", "label", "name"].contains),
              !label.contains(request), !request.isEmpty else { return nil }
        return request.replacingOccurrences(of: #"^layer | layer$"#, with: "", options: .regularExpression)
    }

    struct Layer: Decodable, Sendable {
        let id, name, kind: String
        let parentId: String?
        let visible, locked, assistantProtected: Bool
        let opacity: Double
        let minScale, maxScale: Double?
        var title: String { "\(name.prefix(80)) · \(id)" }
    }

    enum Plan: Sendable {
        case choose([String: String])
        case range(id: String, host: JSONValue, size: JSONValue, args: JSONValue, report: String)
    }

    private static func tree(_ session: Session) throws -> [Layer] {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode([Layer].self, from: Data(session.read("layer.tree.list").jsonText.utf8))
    }

    static func inspect(_ goal: String, plan: Plan?, reply: String, session: inout Session) throws -> Result {
        if let plan, case let .range(id, host, size, args, report) = plan {
            guard reply == extend else { return .done(report + "\nKept the visible range unchanged.") }
            guard session.monitor.remainingWorkflowCalls >= 4, try session.read("host.context.get") == host else {
                throw Block("The view changed or the check reached its limit. Review the current scale again.")
            }
            _ = try session.edit("layer.scale_range.set", args)
            let verified = try tree(session).first { $0.id == id }
            let hidden = try session.read("view.scale_hidden.list", size).arrayValue
            guard let verified, let hidden, !hidden.contains(where: { $0["id"] == .string(id) }),
                  verified.minScale == args["min_scale"]?.doubleValue, verified.maxScale == args["max_scale"]?.doubleValue else {
                throw Block("The new range could not be verified.")
            }
            return .done("Extended the range for \(verified.title) at revision \(session.revision). Scale no longer hides it at the reviewed size. Check the drawing and use Undo to restore the previous range.")
        }

        let layers = try tree(session)
        let host = try session.read("host.context.get")
        let selected = host["selected_layer_ids"]?.arrayValue?.compactMap(\.stringValue) ?? []
        guard let name = target(goal) else { throw Block("Name the layer to check.") }
        let candidates: [Layer]
        if let plan, case .choose(let options) = plan {
            guard let id = options[reply] else { return .done("No layer selected. The map is unchanged.") }
            candidates = layers.filter { $0.id == id }
        } else if ["this", "selected", "layer", "this layer", "it", "that"].contains(name) {
            candidates = selected.isEmpty ? layers : layers.filter { selected.contains($0.id) }
        } else {
            candidates = layers.filter { $0.name.lowercased() == name }
        }
        guard candidates.count == 1, let layer = candidates.first else {
            let choices = candidates.isEmpty ? layers : candidates
            guard !choices.isEmpty, choices.count <= 6 else { throw Block("Select one layer in Layers and ask why this layer is missing.") }
            var options = [String: String]()
            var titles = [String]()
            for (index, item) in choices.enumerated() {
                let title = "\(index + 1). \(item.name.prefix(44)) · \(item.id.prefix(8))"
                options[title] = item.id
                titles.append(title)
            }
            let question = PendingQuestion(question: "Which layer disappeared?", options: titles + ["Cancel"])
            return .ask(.init(revision: session.revision, question: question, diagnostics: .choose(options)))
        }
        var ancestry = [layer]
        while let parent = ancestry.last?.parentId {
            guard let item = layers.first(where: { $0.id == parent }), ancestry.count < layers.count else {
                throw Block("Refresh the layer tree before checking this layer.")
            }
            ancestry.append(item)
        }

        let extent = try session.read("view.extent.get")
        let attached = !host.isNull
        if attached {
            guard host["revision"] == .integer(Int64(clamping: session.revision)), host["view_extent"] == extent else {
                throw Block("Refresh the canvas and select the layer again. The view changed.")
            }
        }
        let dimensions = host["canvas_size"]?.arrayValue ?? [.integer(640), .integer(480)]
        guard dimensions.count == 2, dimensions.allSatisfy({ ($0.doubleValue ?? 0) > 0 }) else {
            throw Block("Open the map canvas to check scale.")
        }
        let size = JSONValue.object(["width": dimensions[0], "height": dimensions[1]])
        var fitted = size.objectValue ?? [:]
        fitted["extent"] = extent
        let view = try session.read("view.fitted_extent.get", .object(fitted))
        guard let crs = try session.read("projection.crs.get").stringValue,
              let scale = try session.read("view.scale.get", size).doubleValue, scale > 0,
              let hidden = try session.read("view.scale_hidden.list", size).arrayValue else {
            throw Block("Check the view size and projection before continuing.")
        }
        let source = try sourceCheck(layer, view: view, session: session)
        let warnings = try session.read("render.warnings.list").arrayValue?.compactMap(\.stringValue) ?? []
        let canvas = attached ? "Canvas" : "Reference view only"
        var lines = ["\(layer.title) · revision \(session.revision)",
                     "\(canvas) \(dimensions[0].jsonText) × \(dimensions[1].jsonText) · \(crs) · 1:\(number(scale))",
                     "Visible extent \(box(view))"]
        var causes = [String]()
        for item in ancestry {
            let owner = item.id == layer.id ? "Layer" : "Parent group"
            if !item.visible { causes.append("\(owner) \(item.title) is hidden. Check its eye in Layers.") }
            if item.opacity == 0 { causes.append("\(owner) \(item.title) has zero opacity.") }
            else if item.opacity < 1 { lines.append("\(owner) opacity \(number(item.opacity * 100))%.") }
        }
        let scaleIDs = hidden.compactMap { $0["id"]?.stringValue }
        let cause = hidden.first { $0["id"] == .string(layer.id) }?["hidden_by"]?.stringValue
        let blockers = ancestry.filter { scaleIDs.contains($0.id) }
        if let cause, let owner = ancestry.first(where: { $0.id == cause }) {
            let limits = [owner.minScale.map { "minimum 1:" + number($0) }, owner.maxScale.map { "maximum 1:" + number($0) }]
            causes.append("Hidden by the scale range of \(owner.title) (\(limits.compactMap { $0 }.joined(separator: ", "))). Zoom into range.")
        }
        if source.offscreen { causes.append("No features intersect this view. Zoom to the source extent.") }
        lines += causes.isEmpty ? ["No confirmed visibility or range blocker."] : ["Confirmed"] + causes
        lines.append(source.detail)
        let above = layers.drop(while: { $0.id != layer.id }).dropFirst().first {
            $0.parentId == layer.parentId && $0.visible && $0.opacity > 0 && !scaleIDs.contains($0.id)
        }
        if let above { lines.append("Possible overlap from \(above.name.prefix(80)), drawn above this layer.") }
        if !warnings.isEmpty {
            lines.append("Last render warnings (may be from an earlier view)")
            lines += warnings.prefix(3).map { String($0.prefix(160)) }
        }
        lines.append("The current rendering is unverified. Check styling and the canvas before changing anything.")
        let report = lines.joined(separator: "\n")
        guard attached, cause == layer.id, blockers.count == 1, causes.count == 1, layer.kind != "group",
              !ancestry.contains(where: { $0.locked || $0.assistantProtected }) else { return .done(report) }
        var args: [String: JSONValue] = ["layer_id": .string(layer.id)]
        if let minimum = layer.minScale { args["min_scale"] = .number(min(minimum, scale)) }
        if let maximum = layer.maxScale { args["max_scale"] = .number(max(maximum, scale)) }
        let change = Plan.range(id: layer.id, host: host, size: size, args: .object(args), report: report)
        let question = PendingQuestion(question: report + "\nExtend just this layer’s range to the current scale?",
                                       options: [extend, keep])
        return .ask(.init(revision: session.revision, question: question, diagnostics: change))
    }

    private static func sourceCheck(_ layer: Layer, view: JSONValue, session: Session) throws -> (detail: String, offscreen: Bool) {
        let args = JSONValue.object(["layer_id": .string(layer.id)])
        guard layer.kind == "vector" else {
            let project = try session.read("view.data_extent.get")
            return ("Combined map bounds \(box(project)). Individual source coverage is unverified.", false)
        }
        guard let description = try? session.read("data.layer.describe", args),
              let count = description["row_count"]?.doubleValue else {
            return ("Source coverage is unknown. Check that the layer is available.", false)
        }
        guard count > 0 else { return ("The source table has no rows.", false) }
        let hits = try session.read("view.feature.query", .object([
            "layer_ids": .array([.string(layer.id)]), "rect": view, "limit": .integer(1)
        ]))
        let crs = description["crs"]?.stringValue ?? "unknown"
        var detail = "Source CRS \(crs)."
        var bounds: JSONValue?
        if count <= 256 {
            let table = try session.read("table.page.query", .object(["layer_id": .string(layer.id), "limit": .integer(256)]))
            let ids = table["rows"]?.arrayValue?.compactMap { $0["feature_id"] } ?? []
            if Double(ids.count) == count {
                bounds = try session.read("view.feature_extent.get", .object(["layer_id": .string(layer.id), "feature_ids": .array(ids)]))
            }
        }
        if let bounds, !bounds.isNull { detail += " Layer extent in map coordinates \(box(bounds))." }
        else { detail += " Full layer bounds unverified." }
        let noHits = hits["features"]?.arrayValue?.isEmpty == true && hits["truncated"] == .bool(false)
        if !noHits { detail += " Features intersect the view." }
        return (detail, noHits)
    }

    static func number(_ value: Double) -> String {
        value.formatted(.number.grouping(.never).precision(.fractionLength(0...2)))
    }
    private static func box(_ value: JSONValue) -> String {
        let coords = ["min_x", "min_y", "max_x", "max_y"].compactMap { value[$0]?.doubleValue }
        return coords.count == 4 ? coords.map(number).joined(separator: ", ") : "unknown"
    }
}
