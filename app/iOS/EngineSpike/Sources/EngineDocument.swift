// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import Foundation

/// A sample package opened in its own engine (or, for `SampleKind.empty`, the
/// engine's untitled document), with what the overlay and the canvas need from
/// it. Everything here is read once after opening. Looking at the document
/// never changes it; only `--save-roundtrip` edits it, and then reads the
/// package it wrote back into a second `OpenedDocument`.
struct OpenedDocument: Sendable {
    /// Which opening this is: the canvas is rebuilt when it changes.
    let instance = UUID()
    let engine: Engine
    let sample: SampleKind
    /// This is the package `--save-roundtrip` wrote, read back: the canvas
    /// starts at its own saved view, whatever `--extent` says.
    var reopened = false
    /// The writable copy that was opened; nil for `SampleKind.empty`.
    let packageURL: URL?
    let packageBytes: Int
    let engineVersion: String
    let crs: String
    let layers: [LayerSummary]
    /// The document's committed view: where the canvas starts without `--extent`.
    let home: ViewExtent
    /// The extent of the document's data in the map CRS, or why it is unknown.
    let dataExtent: Result<ViewExtent?, SamplePackage.Failure>
    /// Whether any layer is terrain, or why the engine could not say.
    let hasTerrain: Result<Bool, SamplePackage.Failure>
    let copyMilliseconds: Int
    let openMilliseconds: Int

    /// Copy the bundled template into Documents and open the copy. Call off
    /// the main thread, as the Mac reads a document; `EngineBootstrap.run`
    /// must have returned first.
    static func open(_ sample: SampleKind) throws -> OpenedDocument {
        let copying = ContinuousClock.now
        let url = sample.isPackage ? try SamplePackage.writableCopy(of: sample) : nil
        let copied = ContinuousClock.now
        let engine = Engine()
        if let url { try engine.openPackage(path: url.path) }
        let opened = ContinuousClock.now
        return describe(engine, sample: sample, packageURL: url,
                        copyMilliseconds: Int((copied - copying) / .milliseconds(1)),
                        openMilliseconds: Int((opened - copied) / .milliseconds(1)))
    }

    /// Read what the overlay and the canvas need from an engine whose
    /// document is already open.
    static func describe(
        _ engine: Engine, sample: SampleKind, packageURL url: URL?, copyMilliseconds: Int, openMilliseconds: Int
    ) -> OpenedDocument {
        func wrap<T>(_ body: () throws -> T) -> Result<T, SamplePackage.Failure> {
            Result(catching: body).mapError { SamplePackage.Failure(description: engineMessage($0)) }
        }
        return OpenedDocument(
            engine: engine, sample: sample, packageURL: url, packageBytes: url.map(SamplePackage.size(of:)) ?? 0,
            engineVersion: engine.version(), crs: engine.crs(), layers: engine.listLayers(),
            home: engine.viewExtent(),
            dataExtent: wrap { try engine.dataExtent() },
            hasTerrain: wrap { try engine.hasTerrainLayers() },
            copyMilliseconds: copyMilliseconds, openMilliseconds: openMilliseconds)
    }
}

extension ViewExtent {
    /// `minx,miny,maxx,maxy`, in the form `--extent` takes.
    var text: String {
        [minX, minY, maxX, maxY].map { String(format: "%.10g", $0) }.joined(separator: ",")
    }
}
