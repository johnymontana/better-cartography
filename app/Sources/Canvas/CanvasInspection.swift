// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation

/// Registration in logical, top-left canvas points. A change in backing
/// invalidates picks, but never changes a map coordinate or its scale.
struct CanvasRegistration: Equatable, Sendable {
    let incarnation: String
    let revision, generation: Int
    let size: CGSize
    let backing: CGFloat
    let extent: ViewExtent

    var fitted: ViewExtent { fitViewExtent(extent: extent, width: size.width, height: size.height) }
    var step: Double { (fitted.maxX - fitted.minX) / size.width }
    var precision: Int { step > 0 && step.isFinite ? Int(min(10, max(0, ceil(-log10(step)) + 1))) : 0 }

    func coordinate(_ point: CGPoint) -> CGPoint {
        CGPoint(x: fitted.minX + point.x * step, y: fitted.maxY - point.y * step)
    }

    func marquee(_ box: ViewExtent) -> CGRect? {
        guard step.isFinite, step > 0 else { return nil }
        let rect = CGRect(x: (box.minX - fitted.minX) / step, y: (fitted.maxY - box.maxY) / step,
                          width: (box.maxX - box.minX) / step, height: (box.maxY - box.minY) / step)
        guard [rect.minX, rect.minY, rect.width, rect.height].allSatisfy(\.isFinite) else { return nil }
        let padded = rect.insetBy(dx: -max(3, (16 - rect.width)/2), dy: -max(3, (16 - rect.height)/2))
        return padded.intersects(CGRect(origin: .zero, size: size)) ? padded : nil
    }
}

struct CanvasSelection: Equatable, Sendable {
    let layer: String
    let ids: Set<Int64>
    let snapshot: String?

    @MainActor static func current(_ state: DocumentState, table: AttributeTableModel?) -> Self? {
        guard let id = state.selectedFeatureLayerID, id == state.selectedLayerID,
              !state.selectedFeatureIDs.isEmpty else { return nil }
        let snapshot = table?.layerID == id ? table?.tileScope?.snapshotId : nil
        if table?.layerID == id, table?.isTileLayer == true {
            guard snapshot != nil, table?.hostSelection == state.selectedFeatureIDs else { return nil }
        }
        return Self(layer: id, ids: state.selectedFeatureIDs, snapshot: snapshot)
    }

    private struct Resolution: Decodable {
        let stale: [Int64]
        let current: [Int64]
        let extent: MeasurementExtent?
    }

    func bounds(_ engine: Engine) throws -> ViewExtent? {
        guard let snapshot else { return try engine.featuresExtent(layerId: layer, featureIds: ids.sorted()) }
        let json = try engine.resolveTileFeatures(layerId: layer, snapshotId: snapshot, featureIds: ids.sorted())
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let result = try decoder.decode(Resolution.self, from: Data(json.utf8))
        guard result.stale.isEmpty, Set(result.current) == ids, let b = result.extent else { return nil }
        return ViewExtent(minX: b.minX, minY: b.minY, maxX: b.maxX, maxY: b.maxY)
    }

    @MainActor func zoom(in document: MapDocument) {
        let revision = document.state.revision
        document.performEngineEdit("Zoom to Selection") { engine in
            guard Int(clamping: engine.revision()) == revision else { return false }
            if let snapshot {
                guard try bounds(engine) != nil else { return false }
                return try TileSelectionInfo.decode(
                    engine.zoomToTileFeatures(layerId: layer, snapshotId: snapshot, featureIds: ids.sorted())).zoomed
            }
            return try engine.zoomToFeatures(layerId: layer, featureIds: ids.sorted())
        }
    }
}

/// Inspection is separate from table selection. It cannot expand an edit
/// target, change the document, or replace a filter in the table.
struct CanvasProbe: Sendable {
    struct Hit: Decodable, Sendable {
        let layerId: String
        let featureId: Int64
    }
    struct Reply: Decodable {
        struct Result: Decodable { let features: [Hit]; let truncated: Bool }
        let outcome: String
        let result: Result?
    }

    let hit: Hit?
    let more: Bool
    let bounds: ViewExtent?

    static func query(_ engine: Engine, frame: CanvasRegistration, point: CGPoint,
                      layers: [String]) throws -> Self? {
        guard !layers.isEmpty else { return Self(hit: nil, more: false, bounds: nil) }
        let xy = frame.coordinate(point)
        let args: [String: Any] = ["point": [xy.x, xy.y], "tolerance": 4 * frame.step,
                                   "limit": 100]
        let bytes = try JSONSerialization.data(withJSONObject: args)
        let result = try engine.invoke(operationId: "view.feature.query", argumentsJson: String(decoding: bytes, as: UTF8.self),
                                       expectedRevision: UInt64(frame.revision), idempotencyKey: nil)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let reply = try decoder.decode(Reply.self, from: Data(result.utf8))
        guard reply.outcome == "success", let matches = reply.result else { return nil }
        let eligible = Set(layers)
        let hits = matches.features.filter { eligible.contains($0.layerId) }
        let hit = hits.first
        let box = try hit.flatMap { try engine.featuresExtent(layerId: $0.layerId, featureIds: [$0.featureId]) }
        guard hit != nil || !matches.truncated else { return nil }
        return Self(hit: hit, more: hits.count > 1, bounds: box)
    }
}

@MainActor @Observable
final class CanvasInspection {
    private(set) var frame: CanvasRegistration?
    private(set) var selection: CanvasSelection?
    private(set) var box: ViewExtent?
    private(set) var checking = false
    var pointer: CGPoint?
    var probe: String?
    var failure: String?
    @ObservationIgnored weak var overlay: CanvasMarquee?
    @ObservationIgnored var resolve: Task<Void, Never>?
    @ObservationIgnored var lookup: Task<Void, Never>?

    var canZoom: Bool { selection != nil && box != nil && frame != nil }

    func suspend() {
        resolve?.cancel(); lookup?.cancel()
        frame = nil; selection = nil; box = nil; checking = false; probe = nil
        overlay?.selection = nil; overlay?.probe = nil
    }

    func settle(_ next: CanvasRegistration, selected: CanvasSelection?, engine: Engine,
                current: @escaping @MainActor () -> Bool) {
        if frame == next && selected == selection { return }
        suspend()
        frame = next
        selection = selected
        guard let selected else { return }
        checking = true
        resolve = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) { try? selected.bounds(engine) }.value
            guard !Task.isCancelled, let self, self.frame == next, selection == selected, current() else { return }
            checking = false
            box = result
            overlay?.selection = result.flatMap(next.marquee)
        }
    }

    func inspect(_ point: CGPoint, engine: Engine, visible: [LayerSummary],
                 current: @escaping @MainActor () -> Bool) {
        guard let frame else { return }
        lookup?.cancel()
        overlay?.probe = nil
        probe = "Inspecting…"
        lookup = Task { [weak self] in
            let ids = visible.map(\.id)
            let result = await Task.detached(priority: .userInitiated) {
                try? CanvasProbe.query(engine, frame: frame, point: point, layers: ids)
            }.value
            guard !Task.isCancelled, let self, self.frame == frame else { return }
            guard current() else { clearProbe(); return }
            if let result, let hit = result.hit, let layer = visible.first(where: { $0.id == hit.layerId }) {
                probe = "\(layer.name) · #\(hit.featureId)" + (result.more ? " · more here" : "")
                overlay?.probe = result.bounds.flatMap(frame.marquee)
            } else {
                probe = result == nil ? "Inspection unavailable" : "No imported feature here"
            }
        }
    }

    func clearProbe() {
        lookup?.cancel()
        overlay?.probe = nil
        probe = nil
    }
}

/// Interaction chrome only. The engine supplies the feature envelope in map
/// coordinates and owns all feature drawing and display-list construction.
final class CanvasMarquee: NSView {
    var selection: CGRect? { didSet { needsDisplay = true } }
    var probe: CGRect? { didSet { needsDisplay = true } }
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func draw(_ dirtyRect: NSRect) {
        for (rect, inspecting) in [(selection, false), (probe, true)] {
            guard let rect else { continue }
            let path = NSBezierPath(roundedRect: rect, xRadius: 4, yRadius: 4)
            NSColor.white.withAlphaComponent(0.9).setStroke()
            path.lineWidth = 3.5; path.stroke()
            (inspecting ? NSColor.labelColor : NSColor.controlAccentColor).setStroke()
            if inspecting { path.setLineDash([4, 3], count: 2, phase: 0) }
            path.lineWidth = 1.75; path.stroke()
        }
    }
}
