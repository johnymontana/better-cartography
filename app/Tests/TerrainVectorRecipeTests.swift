// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Testing

@MainActor @Suite
struct TerrainVectorRecipeTests {
    private func addElevation(to document: MapDocument) throws -> String {
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let source = TerrainSourceSpec(location: .linkedFile(path: dem.path), band: 1, assumeHorizontalCrs: nil,
                                       assumeVerticalUnit: nil, attribution: "")
        try document.engine.setTerrainWritable(writable: true)
        let operation = try document.engine.beginTerrainImport(options: TerrainImportOptions(
            sources: [source], copyIntoMap: false, processingCrs: "EPSG:3857", resolutionM: 500,
            mapScaleDenominator: 100_000, parentId: nil), control: TerrainOperationControl())
        let layer = try document.engine.commitPreparedTerrain(prepared: operation.prepare(), name: "Elevation")
        document.registerEngineUndo(actionName: "Import Elevation")
        return layer.id
    }

    private func contours(_ id: String, interval: Double = 10, replace: Bool = false) -> TerrainVectorRecipe {
        .contours(ContourOptions(sourceLayerId: id, interval: interval, base: 0, feet: false, indexEvery: 3,
                                 indexOffset: -1, simplifyToleranceM: nil, aoi: nil,
                                 replaceLayerId: replace ? id : nil, parentId: nil))
    }

    @Test func contoursPublishAndRegenerateOnlyOnAcceptance() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let source = try addElevation(to: document)
        manager.endUndoGrouping()
        let revision = document.engine.revision()
        let run = TerrainVectorRecipeRun()
        let task = try #require(run.run(contours(source), in: document))
        await task.value
        #expect(try #require(run.featureCount) > 0)
        #expect(document.engine.revision() == revision)
        #expect(document.engine.listLayers().map(\.id) == [source])
        manager.beginUndoGrouping()
        #expect(run.add(to: document, name: "Contours", action: "Add Contours"))
        manager.endUndoGrouping()
        let target = try #require(document.state.selectedLayerID)
        #expect(try document.engine.contourSourceInfo(layerId: target).interval == 10)
        #expect(!run.add(to: document, name: "Duplicate", action: "Add Contours"))
        let regenerate = try #require(run.run(contours(target, interval: 20, replace: true), in: document))
        await regenerate.value
        #expect(try #require(run.featureCount) > 0)
        #expect(try document.engine.contourSourceInfo(layerId: target).interval == 10)
        manager.beginUndoGrouping()
        #expect(run.add(to: document, name: "Ignored", action: "Replace Contours"))
        manager.endUndoGrouping()
        #expect(document.state.selectedLayerID == target)
        #expect(try document.engine.contourSourceInfo(layerId: target).interval == 20)
        manager.undo()
        #expect(try document.engine.contourSourceInfo(layerId: target).interval == 10)
        manager.undo()
        #expect(document.engine.listLayers().map(\.id) == [source])
    }

    @Test func surfaceRetainsActualPreviewUntilAddAndReopensParameters() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let source = try addElevation(to: document)
        document.state.refresh(from: document.engine)
        let model = TerrainSurfaceRecipeModel(document: document)
        model.selectInitialSource()
        #expect(model.sourceID == source)
        model.altitude = "61"
        model.contourInterval = "9"
        let revision = document.engine.revision()
        let ready = try #require(model.run())
        await ready.value
        let preview = try #require(model.stage.surfacePreview, "\(model.stage.message ?? "")")
        #expect(preview.width > 0 && preview.height > 0)
        #expect(preview.rgba.count == 4 * Int(preview.width) * Int(preview.height))
        #expect(document.engine.revision() == revision)
        model.add()
        let group = try #require(document.state.selectedLayerID)
        #expect(try document.engine.terrainSurfaceRecipe(layerId: group)?.altitudeDeg == 61)
        #expect(document.engine.listLayers().filter { $0.parentId == group }.count == 2)
        let reopened = TerrainSurfaceRecipeModel(document: document)
        reopened.reopen(layerID: group)
        #expect(reopened.options?.contourIntervalM == 9)
        #expect(reopened.sourceID == source)
        let stopped = try #require(reopened.run())
        let job = try #require(reopened.stage.jobID)
        reopened.stop()
        await stopped.value
        #expect(document.engine.jobRecord(jobId: job)?.state == .cancelled)
        #expect(reopened.stage.surfacePreview == nil)
    }

    @Test func classesStopAndChangedInputsRetireThePrivateResult() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let source = try addElevation(to: document)
        let recipe = TerrainVectorRecipe.classes(ClassOptions(sourceLayerId: source, kind: .slope,
            boundariesDeg: [0, 5, 15, 30, 45, 90], aoi: nil, replaceLayerId: nil, parentId: nil))
        let run = TerrainVectorRecipeRun()
        let revision = document.engine.revision()
        let stopped = try #require(run.run(recipe, in: document))
        let queuedID = try #require(document.engine.jobList().first {
            $0.operationId == "terrain.classes.run" && $0.state == .queued
        }).id
        run.discard()
        await stopped.value
        #expect(document.engine.jobRecord(jobId: queuedID)?.state == .cancelled)
        #expect(run.featureCount == nil)
        #expect(document.engine.revision() == revision)
        let task = try #require(run.run(recipe, in: document))
        await task.value
        #expect(try #require(run.featureCount) > 0)
        let stagedID = try #require(document.engine.jobList().first {
            $0.operationId == "terrain.classes.run" && $0.state == .running
        }).id
        var boundary = "5"
        run.input(Binding(get: { boundary }, set: { boundary = $0 })).wrappedValue = "8"
        #expect(boundary == "8")
        #expect(document.engine.jobRecord(jobId: stagedID)?.state == .cancelled)
        #expect(run.featureCount == nil)
        #expect(!run.add(to: document, name: "Stale polygons", action: "Add"))
        #expect(document.engine.listLayers().map(\.id) == [source])
    }
}
