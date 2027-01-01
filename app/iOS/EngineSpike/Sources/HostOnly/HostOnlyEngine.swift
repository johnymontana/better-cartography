// Better Cartography — proprietary, see app/LICENSE.
//
// SPIKE(ios): a stand-in for the slice of the CartoEngine module this app
// uses, compiled only into the EngineSpikeHostOnly target (SPIKE_HOST_ONLY).
// It lets the host code (launch arguments, bundled sample copy, MTKView and
// presentation, gestures, overlay, standard output) run in the simulator
// before an iOS engine library exists. It proves nothing about the engine:
// it reads no database and draws a flat colour. A production app has no such
// file; delete it with the host-only target once the engine slice links.
#if SPIKE_HOST_ONLY
import Foundation
import Metal

enum EngineError: Error, Sendable {
    case Failed(message: String)
}

struct ViewExtent: Equatable, Hashable, Sendable {
    var minX: Double
    var minY: Double
    var maxX: Double
    var maxY: Double
}

enum CanvasFrame: Sendable {
    case live
    case settled
}

struct LayerSummary: Sendable {
    var id: String
    var name: String
    var kind: String
    var visible: Bool
}

struct LayerSchema: Sendable {
    var table: String
    var geometryColumn: String
    var geometryType: String?
    var crs: String
    var rowCount: Int64
}

struct SortSpec: Sendable {}

struct TableQuery: Sendable {
    var offset: UInt64
    var limit: UInt32
    var sort: SortSpec?
    var filter: String?
}

struct TablePage: Sendable {
    var total: Int64
}

enum TerrainRenderQualitySpec: Sendable {
    case preview
    case final
}

enum TerrainRenderStageSpec: Sendable {
    case idle
    case ready
    case failed
}

struct TerrainRenderStatusSpec: Sendable {
    var layerId: String
    var quality: TerrainRenderQualitySpec
    var displayedQuality: TerrainRenderQualitySpec?
    var stage: TerrainRenderStageSpec
    var diagnostic: String?
    var cpuNodes: UInt64
    var metalNodes: UInt64
    var fallbackReasons: [String]
}

protocol SceneObserver: AnyObject, Sendable {
    func sceneReady()
}

private let notLinked = "host-only stub: no engine is linked into this build"

/// Checks only that the files the real initialiser requires are in place.
func initializeBundledRuntime(resourceDirectory: String) throws {
    for required in ["gdal/gdalvrt.xsd", "proj/proj.db"] {
        let path = (resourceDirectory as NSString).appendingPathComponent(required)
        guard FileManager.default.fileExists(atPath: path) else {
            throw EngineError.Failed(message: "missing bundled runtime resource \(path) (host-only stub check)")
        }
    }
}

/// The same growth to the view's aspect ratio the engine applies, so the
/// gestures can be tried; the real function is the engine's.
func fitViewExtent(extent: ViewExtent, width: Double, height: Double) -> ViewExtent {
    let spanX = extent.maxX - extent.minX
    let spanY = extent.maxY - extent.minY
    guard width > 0, height > 0, spanX > 0, spanY > 0 else { return extent }
    let centreX = (extent.minX + extent.maxX) / 2
    let centreY = (extent.minY + extent.maxY) / 2
    let scale = max(spanX / width, spanY / height)
    return ViewExtent(minX: centreX - scale * width / 2, minY: centreY - scale * height / 2,
                      maxX: centreX + scale * width / 2, maxY: centreY + scale * height / 2)
}

final class Engine: @unchecked Sendable {
    func version() -> String { "none" }

    /// Checks only that the writable copy is a package directory.
    func openPackage(path: String) throws {
        for required in ["manifest.json", "project.json", "data.duckdb"] {
            let file = (path as NSString).appendingPathComponent(required)
            guard FileManager.default.fileExists(atPath: file) else {
                throw EngineError.Failed(message: "\(file) is missing (host-only stub check)")
            }
        }
    }

    func crs() -> String { "unknown (host-only stub)" }
    func listLayers() -> [LayerSummary] { [] }
    func viewExtent() -> ViewExtent { ViewExtent(minX: 0, minY: 0, maxX: 1000, maxY: 1000) }
    func dataExtent() throws -> ViewExtent? { ViewExtent(minX: -500, minY: -500, maxX: 1500, maxY: 1500) }
    func hasTerrainLayers() throws -> Bool { throw EngineError.Failed(message: notLinked) }
    func describeLayer(layerId: String) throws -> LayerSchema { throw EngineError.Failed(message: notLinked) }
    func checkColumnExpr(layerId: String, expr: String) throws -> String? { throw EngineError.Failed(message: notLinked) }
    func queryTable(layerId: String, query: TableQuery) throws -> TablePage { throw EngineError.Failed(message: notLinked) }
    func fontsReport() throws -> String { throw EngineError.Failed(message: notLinked) }
    func terrainRenderStatus() throws -> [TerrainRenderStatusSpec] { [] }
    func lastRenderWarnings() -> [String] { ["host-only stub: the frame is a flat colour, not a map"] }
    func lastFrameWasStale() -> Bool { false }
    func setSceneObserver(observer: SceneObserver?) {}

    /// Clears the texture to one colour through a render pass on the host's
    /// queue, so the host's drawable, presentation and read-back can be seen
    /// working. The colour follows the extent's centre, so a pan or a zoom
    /// visibly produces a new frame.
    func renderIntoTexture(
        device: UInt64, queue: UInt64, texture: UInt64, width: UInt32, height: UInt32,
        scale: Double, extent: ViewExtent, frame: CanvasFrame
    ) throws {
        guard let queuePointer = UnsafeRawPointer(bitPattern: UInt(queue)),
              let texturePointer = UnsafeRawPointer(bitPattern: UInt(texture))
        else { throw EngineError.Failed(message: "null Metal object") }
        let commandQueue = Unmanaged<AnyObject>.fromOpaque(queuePointer).takeUnretainedValue() as? any MTLCommandQueue
        let target = Unmanaged<AnyObject>.fromOpaque(texturePointer).takeUnretainedValue() as? any MTLTexture
        guard let commandQueue, let target, let commands = commandQueue.makeCommandBuffer() else {
            throw EngineError.Failed(message: "host-only stub: the handles are not a Metal queue and texture")
        }
        func unit(_ value: Double) -> Double {
            let wrapped = (value / 2000).truncatingRemainder(dividingBy: 1)
            return wrapped < 0 ? wrapped + 1 : wrapped
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = target
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(
            red: 0.10 + 0.25 * unit((extent.minX + extent.maxX) / 2),
            green: 0.35 + 0.25 * unit((extent.minY + extent.maxY) / 2),
            blue: 0.45, alpha: 1)
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else {
            throw EngineError.Failed(message: "host-only stub: no render pass for the drawable")
        }
        encoder.endEncoding()
        commands.commit()
    }
}
#endif
