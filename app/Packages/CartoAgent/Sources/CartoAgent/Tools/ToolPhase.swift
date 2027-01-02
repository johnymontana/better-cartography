// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The agent's phases (#502, PLAN §4.9): each presents the five control tools and at most
/// five phase-ranked tools, including explicitly related implemented layer work
/// and an ID prerequisite read, so a turn sees 6 to 10 tools however large the manifest
/// grows. A phase is a set of manifest domains; the rows themselves come from the
/// manifest, never from a list here.
public enum ToolPhase: String, CaseIterable, Codable, Sendable {
    case documentData = "document_data"
    case styleLabels = "style_labels"
    case terrain
    case output
    case control

    /// The manifest domains whose rows this phase presents.
    public var domains: Set<String> {
        switch self {
        case .documentData: ["document", "layer", "view", "projection", "data", "table", "asset", "tile", "catalog"]
        case .styleLabels: ["style", "label"]
        case .terrain: ["terrain"]
        case .output: ["render", "export", "job", "page", "art", "color", "publish"]
        // Per-feature overrides (#876) are listed by discover_capabilities, as an
        // unphased domain would be: in the style phase their summaries outrank the
        // simple style tools.
        case .control: ["capability", "host", "model", "agent", "feature"]
        }
    }

    /// The phase of a manifest domain; a domain no phase names (one a later issue adds)
    /// is presented by `control`, where `discover_capabilities` lists it.
    public static func phase(forDomain domain: String) -> ToolPhase {
        allCases.first { $0.domains.contains(domain) } ?? .control
    }

    /// Words of a request that point at this phase (routing hints, lower case). Pinned by
    /// `PhaseRouterTests`.
    public var vocabulary: Set<String> {
        switch self {
        case .documentData:
            ["layer", "layers", "document", "project", "projection", "reproject", "crs", "epsg", "data",
             "dataset", "import", "table", "attribute", "attributes", "column", "join", "view", "zoom", "pan",
             "extent", "fit", "tile", "tiles", "basemap", "pmtiles", "asset", "group", "ungroup", "rename", "visible",
             "visibility", "hide", "show", "opacity", "lock", "unlock", "undo", "redo", "revision", "geojson",
             "generalization", "simplify", "coverage", "geographic", "editable", "snap", "snapping", "vertex", "vertices", "multipart", "shapefile", "geopackage", "csv", "parquet"]
        case .styleLabels:
            ["style", "styles", "restyle", "colour", "color", "colours", "colors", "fill", "stroke", "outline",
             "symbol", "symbols", "symbology", "rule", "rules", "ramp", "palette", "swatch", "preset", "blue", "red",
             "green", "yellow", "orange", "purple", "brown", "grey", "gray", "black", "white", "pink", "label",
             "thematic", "classify", "quantiles", "choropleth", "proportional", "magnitude", "graduated",
             "labels", "font", "halo", "dash", "dashed", "marker", "markers", "thicker", "thinner"]
        case .terrain:
            ["terrain", "relief", "hillshade", "hillshading", "shade", "shaded", "shading", "elevation", "dem",
             "contour", "contours", "slope", "aspect", "mountain", "mountains", "lidar", "retouch"]
        case .output:
            ["export", "png", "pdf", "svg", "tiff", "geotiff", "jpeg", "jpg", "render", "layout", "dpi",
             "job", "jobs", "cancel"]
        case .control:
            ["capability", "capabilities", "tool", "tools", "model", "models", "agent", "constraint", "constraints", "history", "conversation",
             "settings", "preferences", "help", "window", "sidebar", "clipboard", "selection", "selected"]
        }
    }

    /// The operations a phase falls back on when nothing in the request ranks higher:
    /// routing defaults, not a second list of operations. A default may sit in another
    /// phase's domain (`layer.style.set` is a `layer` row, styling is this phase's work);
    /// the phase presents it too. An id the manifest does not have is skipped;
    /// `PhaseRouterTests` keeps every one resolvable.
    public var defaults: [String] {
        switch self {
        case .documentData:
            ["layer.tree.list", "document.info.describe", "projection.crs.set", "layer.visibility.set",
             "data.file.import"]
        case .styleLabels:
            ["layer.style.get", "layer.style.set", "style.simple.set", "label.simple.set", "label.override.set"]
        case .terrain:
            ["terrain.layer.import", "terrain.pipeline.get", "terrain.preset.apply",
             "terrain.builtin_preset.apply", "terrain.contours.run"]
        case .output:
            ["export.raster.run", "export.svg.run", "render.png.render", "job.registry.list", "job.registry.cancel"]
        case .control:
            ["capability.registry.list", "capability.registry.describe", "model.profile.get", "host.selection.get",
             "capability.engine.describe"]
        }
    }

    /// Request words that name one operation directly ("reproject" → the CRS change).
    /// Routing hints only; unknown ids are skipped.
    static let hints: [String: [String]] = [
        "reproject": ["projection.crs.set"], "projection": ["projection.crs.set", "projection.suggestion.list"],
        "crs": ["projection.crs.set"], "epsg": ["projection.crs.set", "projection.crs.query"],
        "hide": ["layer.visibility.set"], "show": ["layer.visibility.set"], "visible": ["layer.visibility.set"],
        "layers": ["layer.tree.list"], "opacity": ["layer.opacity.set"], "rename": ["layer.name.set"],
        "group": ["layer.tree.group"],
        "generalization": ["data.coverage.get", "data.coverage.preview", "data.coverage.apply"],
        "editable": ["data.editable.get", "data.editable.preview", "data.editable.apply"],
        "snapping": ["data.editable.get", "data.editable.preview", "data.editable.apply"],
        "geographic": ["data.editable.get", "data.editable.preview", "data.editable.apply"],
        "import": ["data.file.import"], "zoom": ["view.extent.set", "view.extent.set_to_data"],
        "undo": ["document.history.undo"], "redo": ["document.history.redo"],
        "style": ["layer.style.set"], "colour": ["layer.style.set", "style.simple.set"],
        "color": ["layer.style.set", "style.simple.set"], "fill": ["style.simple.set"],
        "stroke": ["style.simple.set"], "label": ["label.override.set", "label.simple.set"],
        "labels": ["label.simple.get", "label.simple.set", "label.override.list"],
        "font": ["label.simple.get", "label.simple.set"], "larger": ["label.simple.get", "label.simple.set"],
        "bigger": ["label.simple.get", "label.simple.set"], "smaller": ["label.simple.get", "label.simple.set"],
        "preset": ["style.preset.apply"],
        "thematic": ["style.thematic.list", "style.thematic.get", "style.thematic.query_binding", "style.thematic.get_preset", "style.thematic.preview", "style.thematic.apply", "style.thematic.remove_binding"],
        "classify": ["style.thematic.list", "style.thematic.get", "style.thematic.preview", "style.thematic.apply"],
        "quantiles": ["style.thematic.preview", "style.thematic.apply"],
        "choropleth": ["style.thematic.list", "style.thematic.query_binding", "style.thematic.preview", "style.thematic.apply"],
        "proportional": ["style.thematic.get", "style.thematic.preview", "style.thematic.apply", "style.thematic.query_sizes"],
        "magnitude": ["style.thematic.preview", "style.thematic.apply", "style.thematic.query_sizes"],
        "graduated": ["style.thematic.preview", "style.thematic.apply", "style.thematic.query_sizes"],
        "proposal": ["agent.proposal.begin"], "stand": ["agent.proposal.begin"],
        "overlap": ["agent.proposal.begin_labels"], "overlapping": ["agent.proposal.begin_labels"],
        "export": ["export.raster.run"], "png": ["export.raster.run"], "tiff": ["export.raster.run"],
        "geotiff": ["export.raster.run"], "jpeg": ["export.raster.run"], "svg": ["export.svg.run"],
        "cancel": ["job.registry.cancel"],
        "hillshade": ["terrain.builtin_preset.apply"], "retouch": ["terrain.retouch.apply"], "contour": ["terrain.contours.run"], "contours": ["terrain.contours.run"],
    ]

    /// Request words that rank operations first among the tools of whichever phase
    /// presents them, without choosing the phase or the plan order (`hints` do both):
    /// "what is selected?" and "what is on this page?" read the host's selection and
    /// the project card, which name the page, its selected artwork and frames by id
    /// (#911). Not in `hints`, so "make the selected layer blue" still starts styling
    /// and "Add data: … for the selected polygon" stays a catalog request.
    static let rankingHints: [String: [String]] = [
        // Keep style inspection ahead of incidental "inspect" matches in
        // label summaries when the ID prerequisite occupies the last slot.
        "style": ["layer.style.get"],
        "selected": ["host.selection.get", "agent.context.get"],
        "selection": ["host.selection.get", "agent.context.get"],
        "page": ["host.selection.get", "agent.context.get"],
    ]

    static let colourWords: Set<String> = ["blue", "red", "green", "yellow", "orange", "purple", "brown", "grey",
                                           "gray", "black", "white", "pink"]
}
