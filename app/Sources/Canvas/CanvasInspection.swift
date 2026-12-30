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

    var width: UInt32 { UInt32(size.width.rounded()) }
    var height: UInt32 { UInt32(size.height.rounded()) }

    /// The renderer already applied the map transform, clips, offsets and
    /// visibility rules to this envelope. Only add a few points of chrome.
    func marquee(_ box: ViewExtent) -> CGRect? {
        let rect = CGRect(x: box.minX, y: box.minY, width: box.maxX - box.minX, height: box.maxY - box.minY)
        guard [rect.minX, rect.minY, rect.width, rect.height].allSatisfy(\.isFinite) else { return nil }
        let padded = rect.insetBy(dx: -max(3, (16 - rect.width)/2), dy: -max(3, (16 - rect.height)/2))
        let visible = padded.intersection(CGRect(origin: .zero, size: size).insetBy(dx: 1.5, dy: 1.5))
        return visible.isEmpty ? nil : visible
    }
}

struct CanvasSelection: Equatable, Sendable {
    let layer: String
    let ids: Set<Int64>
    let snapshot: String?

    @MainActor static func current(_ state: DocumentState, table: AttributeTableModel?) -> Self? {
        guard let id = state.selectedFeatureLayerID, id == state.selectedLayerID,
              !state.selectedFeatureIDs.isEmpty else { return nil }
        if let table, table.layerID == id,
           table.isTileLayer || table.selection == state.selectedFeatureIDs {
            guard table.hostSelection == state.selectedFeatureIDs else { return nil }
            return Self.fromTable(table, state: state)
        }
        return Self(layer: id, ids: state.selectedFeatureIDs, snapshot: nil)
    }

    @MainActor static func fromTable(_ table: AttributeTableModel, state: DocumentState) -> Self? {
        guard let id = table.layerID, id == state.selectedLayerID else { return nil }
        let ids = table.hostSelection
        guard !ids.isEmpty, ids == table.selection,
              state.selectedFeatureLayerID == id, state.selectedFeatureIDs == ids else { return nil }
        if table.isTileLayer {
            guard let snapshot = table.tileScope?.snapshotId else { return nil }
            return Self(layer: id, ids: ids, snapshot: snapshot)
        }
        guard table.hasCurrentRows(ids, revision: state.revision) else { return nil }
        return Self(layer: id, ids: ids, snapshot: nil)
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

@MainActor @Observable
final class CanvasInspection {
    private(set) var frame: CanvasRegistration?
    private(set) var selection: CanvasSelection?
    private(set) var box: ViewExtent?
    private(set) var painted: ViewExtent?
    private(set) var checking = false
    var horizontalUnit: String?
    var pointer: CGPoint?
    var probe: String?
    var failure: String?
    @ObservationIgnored weak var overlay: CanvasMarquee?
    @ObservationIgnored var resolve: Task<Void, Never>?
    @ObservationIgnored var lookup: Task<Void, Never>?

    var canZoom: Bool { selection != nil && box != nil && frame != nil }

    func suspend() {
        resolve?.cancel(); lookup?.cancel()
        frame = nil; selection = nil; box = nil; painted = nil; checking = false; probe = nil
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
            let (destination, ink) = await Task.detached(priority: .userInitiated) {
                let destination = try? selected.bounds(engine)
                let bounds = try? engine.canvasSelectionBounds(width: next.width, height: next.height,
                                                             layerId: selected.layer, featureIds: selected.ids.sorted())
                return (destination, bounds)
            }.value
            guard !Task.isCancelled, let self, self.frame == next, selection == selected, current() else { return }
            checking = false
            box = destination
            painted = destination == nil ? nil : ink
            overlay?.selection = painted.flatMap(next.marquee)
        }
    }

    func inspect(_ point: CGPoint, engine: Engine, visible: [LayerSummary],
                 current: @escaping @MainActor () -> Bool) {
        guard let frame else { return }
        lookup?.cancel()
        overlay?.probe = nil
        probe = "Inspecting…"
        lookup = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result { try engine.canvasFeatureAt(width: frame.width, height: frame.height, x: point.x, y: point.y) }
            }.value
            guard !Task.isCancelled, let self, self.frame == frame else { return }
            guard current() else { clearProbe(); return }
            switch result {
            case .success(let hit?):
                guard let layer = visible.first(where: { $0.id == hit.layerId }) else {
                    probe = "Feature unavailable"
                    return
                }
                probe = "\(layer.name) · #\(hit.featureId)"
                overlay?.probe = frame.marquee(hit.bounds)
            case .success(nil): probe = "No painted feature here"
            case .failure: probe = "Inspection unavailable"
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
    var didChange: (() -> Void)?
    var selection: CGRect? { didSet { needsDisplay = true; if oldValue != selection { didChange?() } } }
    var probe: CGRect? { didSet { needsDisplay = true; if oldValue != probe { didChange?() } } }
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
