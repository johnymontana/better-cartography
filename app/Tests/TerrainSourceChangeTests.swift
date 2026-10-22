// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// #318: Copy into Map and Relink… run their preparation off the main
/// thread and then commit. The request must outlive the call that starts it,
/// or the commit is skipped and no Undo step appears.
@MainActor @Suite
struct TerrainSourceChangeTests {
    @Test func copyIntoMapCommitsAndRegistersItsUndoStep() async throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let fixture = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let dem = directory.appendingPathComponent("dem.tif")
        try FileManager.default.copyItem(at: fixture, to: dem)

        let document = MapDocument()
        defer { document.close() }
        let source = TerrainSourceSpec(location: .linkedFile(path: dem.path), band: 1,
                                       assumeHorizontalCrs: nil, assumeVerticalUnit: nil, attribution: "")
        let control = try TerrainOperationControl()
        try document.engine.setTerrainWritable(writable: true)
        let operation = try document.engine.beginTerrainImport(options: TerrainImportOptions(
            sources: [source], copyIntoMap: false, processingCrs: "EPSG:3857", resolutionM: 500,
            mapScaleDenominator: 100_000, parentId: nil), control: control)
        let prepared = try operation.prepare()
        let layer = try document.engine.commitPreparedTerrain(prepared: prepared, name: "Relief")
        document.registerEngineUndo(actionName: "Import “\(layer.name)”")
        let linked = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: try document.engine.terrainSourceConflicts(layerId: layer.id, sourcesJson: nil))
        #expect(linked.recorded.locationKinds == ["linked_file"])

        let task = try #require(document.copyTerrainSourceIntoMap(layerID: layer.id))
        await task.value
        #expect(document.undoManager?.undoActionName == "Copy DEM of “Relief” into map")
        let managed = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: try document.engine.terrainSourceConflicts(layerId: layer.id, sourcesJson: nil))
        #expect(managed.recorded.locationKinds == ["managed"])
    }
}
