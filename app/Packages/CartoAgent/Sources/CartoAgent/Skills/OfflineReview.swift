// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Report only recorded source facts, live local checks and explicit gaps.
/// Reading a map without the network and regenerating its data are separate.
enum OfflineReview {
    typealias Session = MapCheck.Session

    static func matches(_ goal: String) -> Bool {
        let pattern = #"^(?:(?:can i|can we|could i) (?:take|use|view|render|open|recompute|rerun) (?:this|my|the|these) (?:map|project|layers|results|analysis) (?:offline|without (?:a network|internet|wi-fi))|(?:will|does) (?:this|the|my) (?:map|project) (?:work|render|open) (?:offline|without internet)|(?:check|review) (?:the |my |this map[’']s )?offline (?:readiness|coverage)|(?:what|which layers) (?:will |would )?(?:work|need internet|be missing) offline|is (?:this|my) map ready (?:for offline use|to take offline))[.!?]?$"#
        return SkillDiscovery.intent(goal).range(of: pattern, options: .regularExpression) != nil
    }

    private struct Layer: Decodable {
        struct State: Decodable { let state: String }
        struct Pinning: Decodable {
            let state: String
            let files: Int?
            let gaps: [JSONValue]?
        }
        let layer_id, layer_name, kind: String
        let state: State
        let source_pinning: Pinning
        let covered_area, requested_area: JSONValue?
        let linked_files: [String]
        var args: JSONValue { .object(["layer_id": .string(layer_id)]) }
        var links: String {
            linked_files.prefix(3).map { String(($0 as NSString).lastPathComponent.prefix(56)) }.joined(separator: ", ")
        }
    }

    /// An envelope comparison can rule out full coverage. Even an enclosing
    /// rectangle does not establish contiguous data, resolution or nodata.
    private struct Bounds {
        let left, bottom, right, top: Double
        init?(_ data: JSONValue?, geographic: Bool = false) {
            guard let left = data?[geographic ? "west" : "min_x"]?.doubleValue,
                  let right = data?[geographic ? "east" : "max_x"]?.doubleValue,
                  let bottom = data?[geographic ? "south" : "min_y"]?.doubleValue,
                  let top = data?[geographic ? "north" : "max_y"]?.doubleValue,
                  left < right, bottom < top else { return nil }
            self.left = left
            self.bottom = bottom
            self.right = right
            self.top = top
        }

        func contains(_ other: Self) -> Bool {
            left <= other.left && bottom <= other.bottom && right >= other.right && top >= other.top
        }
    }

    private static func view(_ session: Session) throws -> Bounds? {
        let extent = try session.read("view.extent.get")
        let host = try session.read("host.context.get")
        guard !host.isNull else { return Bounds(extent) }
        guard host["view_extent"] == extent, host["revision"] == .integer(Int64(clamping: session.revision)),
              let size = host["canvas_size"]?.arrayValue, size.count == 2 else { return nil }
        return Bounds(try? session.read("view.fitted_extent.get",
            .object(["extent": extent, "width": size[0], "height": size[1]])))
    }

    private static func coverage(_ layer: Layer, view: Bounds?, session: Session) -> String {
        guard let area = layer.covered_area, let delivered = Bounds(area, geographic: true) else {
            return "Area coverage unknown."
        }
        var detail = ""
        if let request = Bounds(layer.requested_area?["bounds"], geographic: true), !delivered.contains(request) {
            detail = " The recorded bounds do not span the original request."
        }
        guard let view, let mapped = Bounds(try? session.read("view.lonlat_extent.get", .object(["bounds": area]))) else {
            return "Coverage of this view is unknown." + detail
        }
        return (mapped.contains(view) ? "Source bounds include this view." : "Limited coverage of this view.") + detail
    }

    private static func render(_ layer: Layer, session: Session) -> String {
        switch layer.state.state {
        case "needs_network":
            return "Needs network. Plan a separate offline source."
        case "offline": break
        default: return "Unknown source. Check the layer’s source record."
        }
        if layer.kind == "terrain" {
            let conflicts = try? session.read("terrain.source_conflict.list", layer.args)
            let verified = try? session.verifyTerrain(layer.layer_id)
            let missing = conflicts?["conflicts"]?.arrayValue?.filter { $0["code"] == .string("linked_file_missing") } ?? []
            if !missing.isEmpty {
                let paths = missing.compactMap { $0["detail"]?["path"]?.stringValue }
                let names = paths.map { String(($0 as NSString).lastPathComponent.prefix(56)) }
                return "Missing link \(names.isEmpty ? layer.links : names.prefix(3).joined(separator: ", ")). Restore or relink before rendering or recomputing."
            }
            guard verified?["ready"] == .bool(true) else {
                return "Elevation unavailable or unverified. Check \(layer.links.isEmpty ? "the package inputs" : layer.links) before rendering or recomputing."
            }
            return layer.linked_files.isEmpty ? "Packaged elevation inputs verified." :
                "Elevation inputs verified here. Keep \(layer.links) with this Mac or copy into the map."
        }
        if !layer.linked_files.isEmpty {
            if layer.kind == "raster", let raster = try? session.read("data.raster.get", layer.args),
               raster.objectValue != nil {
                return "Raster opens here. Keep \(layer.links) available outside the package."
            }
            return "Unverified external link \(layer.links). Check for missing files or relink."
        }
        return "Stored map data can render offline."
    }

    private static func pinning(_ layer: Layer, sources: JSONValue) -> String {
        if sources["unreadable"]?.arrayValue?.contains(where: { $0["layer_id"] == .string(layer.layer_id) }) == true {
            return "Unknown catalog record. Check the source."
        }
        guard let record = sources["sources"]?.arrayValue?.first(where: { $0["layer_id"] == .string(layer.layer_id) })?["source"] else {
            return layer.source_pinning.state == "not_applicable" ? "" : "Source record unavailable."
        }
        let completeness = record["completeness"]?.stringValue
        let caveat = completeness == "complete" ? "" : " Delivery \(completeness == "partial" ? "partial" : "unknown")."
        switch layer.source_pinning.state {
        case "pinned": return "Pinned source files \(layer.source_pinning.files ?? 0)." + caveat
        case "partial", "not_pinned":
            let codes = layer.source_pinning.gaps?.compactMap { $0["code"]?.stringValue } ?? []
            let reason = codes.isEmpty ? "" : " (\(codes.prefix(3).joined(separator: ", ")))"
            let state = layer.source_pinning.state == "partial" ? "Partly pinned" : "Source files unpinned"
            return "\(state)\(reason). Review source gaps before reuse." + caveat
        default: return "Source file status unknown." + caveat
        }
    }

    private static func rerun(_ layer: Layer, recipes: [JSONValue], session: Session) -> String {
        if let recipe = recipes.first(where: { $0["layer"] == .string(layer.layer_id) }) {
            return recipe["stale"] == .bool(false)
                ? "Recipe inputs match. Recompute separately."
                : "Inputs changed or missing. Review the saved recipe before recomputing."
        }
        guard layer.kind == "vector", layer.state.state == "offline", layer.linked_files.isEmpty else { return "" }
        guard let lineage = try? session.read("terrain.vector_lineage.get", layer.args)["lineage"] else {
            return "Regeneration unknown."
        }
        return lineage.isNull ? "" : "Generated features are stored. Verify the original elevation inputs before regenerating."
    }

    static func inspect(_ session: Session) throws -> MapCheck.Result {
        let readiness = try session.read("catalog.offline.describe")
        let sources = try session.read("catalog.source.list")
        guard let rows = readiness["layers"], sources["sources"]?.arrayValue != nil, sources["unreadable"]?.arrayValue != nil else {
            throw MapCheck.Block("The source inventory could not be verified.")
        }
        let layers = try JSONDecoder().decode([Layer].self, from: Data(rows.jsonText.utf8))
        guard !layers.isEmpty else { return .done("No layers to check. Offline coverage is unknown.") }
        let viewport = try view(session)
        let hidden = Set(try MapDiagnostics.tree(session).filter { !$0.visible }.map(\.id))
        let vector = try? session.read("data.derived.list").arrayValue
        let raster = try? session.read("data.raster.list").arrayValue
        let recipes = (vector ?? []) + (raster ?? [])
        var lines = ["Offline check for the current view · revision \(session.revision)"]
        if vector == nil || raster == nil { lines.append("Some saved recipes could not be checked. Regeneration remains unverified.") }
        for layer in layers.prefix(24) {
            let visibility = hidden.contains(layer.layer_id) ? " · hidden" : ""
            let title = "\(layer.layer_name.prefix(64)) · \(layer.layer_id.prefix(8))\(visibility)"
            let details = [
                render(layer, session: session),
                pinning(layer, sources: sources),
                coverage(layer, view: viewport, session: session),
                rerun(layer, recipes: recipes, session: session)
            ].filter { !$0.isEmpty }
            lines.append(title + "\n" + details.joined(separator: " "))
        }
        if layers.count > 24 { lines.append("\(layers.count - 24) more layers remain unverified.") }
        lines.append("Bounds and visited tiles do not prove continuous offline coverage. Preview the area offline before leaving.")
        lines.append("No changes or downloads. Pinning, downloading and relinking each need separate permission.")
        return .done(lines.joined(separator: "\n\n"))
    }
}
