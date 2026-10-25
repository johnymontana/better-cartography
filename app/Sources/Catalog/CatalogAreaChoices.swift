// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

// #778, CAT-02: the catalog's route corridor, selected polygon and typed
// bounds. Board 04 (design/native-v0.2/boards/04-catalog.jpg): the Area
// picker's "Route Corridor · 500 m", the plan inspector's area detail and
// the coverage preview's outline of the buffer. The engine freezes every
// area, validates it and draws its outline in the map CRS; these views only
// choose the kind and present what the plan says.

// MARK: Types (catalog.schema.json)

/// A feature of a layer by its `rowid` (the attribute table's feature id),
/// bound to the layer revision the engine read it at.
struct CatalogFeatureBinding: Codable, Equatable, Hashable, Sendable {
    var layerId: String
    var featureId: Int64
    var layerRevision: UInt64?
}

/// With Clip to area: keep the intersecting features whole, or cut them to
/// the area. A raster is always cropped to the area's envelope.
enum CatalogAreaRule: String, Codable, Equatable, Hashable, Sendable, CaseIterable {
    case intersect, clip

    var title: String {
        switch self {
        case .intersect: "Intersect"
        case .clip: "Clip"
        }
    }
}

/// A corridor's or polygon's exact shape: lon/lat WKT and its area.
struct CatalogAreaFootprint: Codable, Equatable, Hashable, Sendable {
    var wkt: String
    var areaKm2: Double
}

/// A corridor or polygon in the map CRS, for the coverage preview only.
struct CatalogAreaOutline: Codable, Equatable, Hashable, Sendable {
    var crs: String
    var extent: CatalogBbox
    var rings: [[[Double]]]
}

/// A floating-point estimate that may be unknown (the requested area).
struct CatalogAreaEstimate: Codable, Equatable, Hashable, Sendable {
    var value: Double?
    var reason: String?
}

// MARK: Presentation rules

enum CatalogAreaChoices {
    static let defaultDistanceM: Double = 500
    static let distanceRange: ClosedRange<Double> = 1...100_000
    static let lonLatLabel = "EPSG:4326 · longitude, latitude (degrees)"
    static let selectLineHelp = "Select one line feature in the attribute table"
    static let selectPolygonHelp = "Select one polygon feature in the attribute table"

    /// `500 m`, `1.5 km`.
    static func metres(_ value: Double) -> String {
        if value >= 1000 {
            return "\((value / 1000).formatted(.number.precision(.fractionLength(0...2)))) km"
        }
        return "\(value.formatted(.number.precision(.fractionLength(0...1)))) m"
    }

    /// `≈ 2.45 km²`, or `Unknown · <reason>`.
    static func area(_ estimate: CatalogAreaEstimate) -> String {
        guard let value = estimate.value else {
            return "Unknown · \(estimate.reason.flatMap { $0.isEmpty ? nil : $0 } ?? "not given")"
        }
        let digits = value < 10 ? 0...2 : 0...0
        return "≈ \(value.formatted(.number.precision(.fractionLength(digits)))) km²"
    }

    /// What the area kind is, under its title: the board's "Buffer of …".
    static func detail(_ kind: CatalogAreaKind, layerName: (String) -> String?) -> String? {
        switch kind {
        case .routeCorridor(let line, let distanceM, let feature):
            if let feature {
                return "Buffer of \(featureName(feature, layerName)) by \(metres(distanceM))\(revision(feature))"
            }
            return "Buffer of a \(line.count)-vertex line by \(metres(distanceM))"
        case .selectedPolygon(let feature):
            return "\(featureName(feature, layerName).capitalizedFirst)\(revision(feature))"
        case .typedBounds(let b):
            return "\(CatalogText.bounds(b)) · typed"
        default:
            return nil
        }
    }

    /// `“rivers” feature 0`, or `feature 0` when the layer is not known.
    private static func featureName(_ feature: CatalogFeatureBinding, _ layerName: (String) -> String?) -> String {
        layerName(feature.layerId).map { "“\($0)” feature \(feature.featureId)" } ?? "feature \(feature.featureId)"
    }

    private static func revision(_ feature: CatalogFeatureBinding) -> String {
        feature.layerRevision.map { " · layer revision \($0)" } ?? ""
    }

    /// The plan's outline when the plan is for `kind`: the frozen kind has
    /// the line and layer revision filled in, so the request's distance and
    /// feature (or line) are compared, not the whole kind.
    static func outline(of plan: CatalogAcquisitionPlan, for kind: CatalogAreaKind) -> CatalogAreaOutline? {
        let matches: Bool = switch (plan.area.kind, kind) {
        case let (.routeCorridor(line, distance, feature), .routeCorridor(asked, askedDistance, askedFeature)):
            distance == askedDistance && (askedFeature.map { $0.layerId == feature?.layerId && $0.featureId == feature?.featureId }
                ?? (feature == nil && line == asked))
        case let (.selectedPolygon(feature), .selectedPolygon(asked)):
            feature.layerId == asked.layerId && feature.featureId == asked.featureId
        default: false
        }
        return matches ? plan.areaOutline : nil
    }

    /// Whether the plan's descriptor is a raster (cutting does not apply).
    static func isRaster(_ descriptor: CatalogDatasetDescriptor?) -> Bool {
        descriptor?.geometry.isRaster ?? false
    }

    /// The rings of `outline` mapped into a `frame`-sized image that renders
    /// `extent` grown to the frame's aspect around its centre (the engine's
    /// `Bbox::fit_aspect`), y down.
    nonisolated static func project(_ outline: CatalogAreaOutline, into frame: CGSize) -> [[CGPoint]] {
        let e = outline.extent
        var width = e.maxX - e.minX, height = e.maxY - e.minY
        guard width > 0, height > 0, frame.width > 0, frame.height > 0 else { return [] }
        let aspect = frame.width / frame.height
        if width / height < aspect { width = height * aspect } else { height = width / aspect }
        let cx = (e.minX + e.maxX) / 2, cy = (e.minY + e.maxY) / 2
        let minX = cx - width / 2, maxY = cy + height / 2
        return outline.rings.map { ring in
            ring.compactMap { p in
                guard p.count >= 2 else { return nil }
                return CGPoint(x: (p[0] - minX) / width * frame.width, y: (maxY - p[1]) / height * frame.height)
            }
        }
    }
}

// MARK: Choosing an area

extension CatalogSearchModel {
    /// The one feature selected in the attribute table, when exactly one is.
    var singleSelectedFeature: CatalogFeatureBinding? {
        let state = document.state
        guard let layer = state.selectedFeatureLayerID, state.selectedFeatureIDs.count == 1,
              let id = state.selectedFeatureIDs.first else { return nil }
        return CatalogFeatureBinding(layerId: layer, featureId: id, layerRevision: nil)
    }

    /// Why Route corridor… or Selected polygon is disabled; `nil` when one
    /// feature is selected. The engine checks its geometry type.
    func areaFeatureHelp(polygon: Bool) -> String? {
        singleSelectedFeature == nil ? (polygon ? CatalogAreaChoices.selectPolygonHelp : CatalogAreaChoices.selectLineHelp) : nil
    }

    func chooseTypedBounds(_ bounds: CatalogGeographicBounds) {
        chooseArea(.typedBounds(bounds: bounds))
    }

    /// A corridor around the selected line feature; the engine reads its
    /// geometry and binds it to the layer's revision.
    func chooseRouteCorridor(distanceM: Double) {
        guard let feature = singleSelectedFeature else { return }
        chooseArea(.routeCorridor(line: [], distanceM: distanceM, feature: feature))
    }

    func chooseSelectedPolygon() {
        guard let feature = singleSelectedFeature else { return }
        chooseArea(.selectedPolygon(feature: feature))
    }

    /// The current corridor distance, or the default.
    var corridorDistanceM: Double {
        if case .routeCorridor(_, let d, _) = areaKind { return d }
        return CatalogAreaChoices.defaultDistanceM
    }
}

/// The Area picker's choices that open a popover.
enum CatalogAreaChoice: String, Identifiable {
    case typedBounds, routeCorridor
    var id: String { rawValue }
}

// MARK: Popovers

/// W/S/E/N fields in lon/lat degrees, with the CRS shown (CAT-02).
struct CatalogTypedBoundsPopover: View {
    let initial: CatalogGeographicBounds?
    let onChoose: (CatalogGeographicBounds) -> Void
    @State private var west = ""
    @State private var south = ""
    @State private var east = ""
    @State private var north = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Typed Bounds").font(.headline)
            Text(CatalogAreaChoices.lonLatLabel).font(.caption).foregroundStyle(.secondary)
            Grid(alignment: .leading, horizontalSpacing: 8, verticalSpacing: 6) {
                GridRow { field("West", $west); field("East", $east) }
                GridRow { field("South", $south); field("North", $north) }
            }
            Text("West greater than east crosses 180°; the plan says how to split it.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Plan") { if let bounds { onChoose(bounds) } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(bounds == nil)
            }
        }
        .padding(12)
        .frame(width: 300)
        .onAppear {
            guard let b = initial else { return }
            west = CatalogText.degrees(b.west); south = CatalogText.degrees(b.south)
            east = CatalogText.degrees(b.east); north = CatalogText.degrees(b.north)
        }
    }

    /// The four numbers, when each parses; the engine checks the ranges.
    var bounds: CatalogGeographicBounds? {
        Self.parse(west: west, south: south, east: east, north: north)
    }

    static func parse(west: String, south: String, east: String, north: String) -> CatalogGeographicBounds? {
        let values = [west, south, east, north].map { Double($0.trimmingCharacters(in: .whitespaces)) }
        guard let w = values[0], let s = values[1], let e = values[2], let n = values[3],
              [w, s, e, n].allSatisfy(\.isFinite) else { return nil }
        return CatalogGeographicBounds(west: w, south: s, east: e, north: n)
    }

    private func field(_ title: String, _ text: Binding<String>) -> some View {
        LabeledContent(title) {
            TextField(title, text: text).labelsHidden().frame(width: 90).multilineTextAlignment(.trailing)
                .accessibilityLabel("\(title), degrees")
        }
    }
}

/// The corridor's distance in metres, around the one selected line.
struct CatalogCorridorPopover: View {
    let initial: Double
    let disabledReason: String?
    let onChoose: (Double) -> Void
    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Route Corridor").font(.headline)
            Text("A buffer of the selected line feature.").font(.caption).foregroundStyle(.secondary)
            LabeledContent("Distance") {
                HStack(spacing: 4) {
                    TextField("Distance", text: $text).labelsHidden().frame(width: 90)
                        .multilineTextAlignment(.trailing)
                        .accessibilityLabel("Distance, metres")
                    Text("m").foregroundStyle(.secondary)
                }
            }
            if let disabledReason {
                Label(disabledReason, systemImage: "info.circle").font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                Spacer()
                Button("Plan") { if let distance { onChoose(distance) } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(distance == nil || disabledReason != nil)
            }
        }
        .padding(12)
        .frame(width: 280)
        .onAppear { text = initial.formatted(.number.grouping(.never)) }
    }

    /// 1 to 100 000 metres.
    var distance: Double? { Self.parse(text) }

    static func parse(_ text: String) -> Double? {
        guard let value = Double(text.trimmingCharacters(in: .whitespaces)),
              CatalogAreaChoices.distanceRange.contains(value) else { return nil }
        return value
    }
}

extension View {
    /// The typed-bounds and corridor popovers of the Area picker.
    func catalogAreaChoicePopovers(model: CatalogSearchModel, choosing: Binding<CatalogAreaChoice?>) -> some View {
        popover(item: choosing, arrowEdge: .top) { choice in
            switch choice {
            case .typedBounds:
                CatalogTypedBoundsPopover(initial: {
                    if case .typedBounds(let b) = model.areaKind { return b }
                    return nil
                }()) { bounds in model.chooseTypedBounds(bounds); choosing.wrappedValue = nil }
            case .routeCorridor:
                CatalogCorridorPopover(initial: model.corridorDistanceM,
                                       disabledReason: model.areaFeatureHelp(polygon: false)) { distance in
                    model.chooseRouteCorridor(distanceM: distance); choosing.wrappedValue = nil
                }
            }
        }
    }
}

// MARK: Picker items

extension CatalogAreaPicker {
    static let typedBounds = "choose_typed_bounds"
    static let routeCorridor = "choose_route_corridor"
    static let selectedPolygon = "choose_selected_polygon"

    /// The #778 items, after Place…. `polygonHelp` is why Selected polygon
    /// is disabled (no single feature is selected); `nil` enables it.
    @MainActor @ViewBuilder
    static func choiceItems(_ kind: CatalogAreaKind, polygonHelp: String? = nil) -> some View {
        Divider()
        switch kind {
        case .routeCorridor, .selectedPolygon, .typedBounds: Text(kind.title).tag(kind.name)
        default: EmptyView()
        }
        Text("Route corridor…").tag(routeCorridor)
        Text(selectedPolygonTitle(polygonHelp))
            .tag(selectedPolygon)
            .disabled(polygonHelp != nil)
            .help(polygonHelp ?? "The polygon selected in the attribute table")
        Text("Typed bounds…").tag(typedBounds)
    }

    /// The Selected polygon item; disabled, it says why in the menu itself.
    static func selectedPolygonTitle(_ help: String?) -> String {
        guard let help else { return "Selected polygon" }
        return "Selected polygon (\(help.prefix(1).lowercased() + help.dropFirst()))"
    }

    /// Handles a #778 tag; `true` when it was one.
    @MainActor
    static func choose(_ tag: String, model: CatalogSearchModel, choosing: Binding<CatalogAreaChoice?>) -> Bool {
        switch tag {
        case typedBounds: choosing.wrappedValue = .typedBounds
        case routeCorridor: choosing.wrappedValue = .routeCorridor
        case selectedPolygon: model.chooseSelectedPolygon()
        case "route_corridor", "selected_polygon", "typed_bounds": break
        default: return false
        }
        return true
    }
}

/// The area rule beside Clip to area: an intended deviation from board 04's
/// single checkbox (CAT-02 asks to choose intersection or a clipped copy).
struct CatalogAreaRulePicker: View {
    @Bindable var model: CatalogSearchModel

    var body: some View {
        Picker("Area rule", selection: $model.areaRule) {
            ForEach(CatalogAreaRule.allCases, id: \.self) { Text($0.title).tag($0) }
        }
        .labelsHidden()
        .fixedSize()
        .disabled(!model.clip || CatalogAreaChoices.isRaster(model.descriptor))
        .help(CatalogAreaChoices.isRaster(model.descriptor)
              ? "A raster is cropped to the area's envelope"
              : "Intersect keeps every feature that meets the area whole; Clip cuts each one to the area")
    }
}

/// The same choices inside the area chip's editor popover (board 04's
/// "Understood as" chips), which cannot open a second popover.
struct CatalogAreaChoiceInline: View {
    let model: CatalogSearchModel
    let choice: CatalogAreaChoice
    let done: () -> Void

    var body: some View {
        switch choice {
        case .typedBounds:
            CatalogTypedBoundsPopover(initial: nil) { bounds in model.chooseTypedBounds(bounds); done() }
                .padding(-12)
        case .routeCorridor:
            CatalogCorridorPopover(initial: model.corridorDistanceM,
                                   disabledReason: model.areaFeatureHelp(polygon: false)) { distance in
                model.chooseRouteCorridor(distanceM: distance); done()
            }
            .padding(-12)
        }
    }
}

/// Rings given as fractions (0…1) of the rect they are drawn in.
struct CatalogAreaOutlineShape: Shape {
    let rings: [[CGPoint]]

    func path(in rect: CGRect) -> Path {
        var path = Path()
        for ring in rings where ring.count > 1 {
            let points = ring.map { CGPoint(x: rect.minX + $0.x * rect.width, y: rect.minY + $0.y * rect.height) }
            path.addLines(points)
            path.closeSubpath()
        }
        return path
    }
}

private extension String {
    var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() }
}
