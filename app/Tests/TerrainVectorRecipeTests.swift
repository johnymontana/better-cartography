// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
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

    @Test func contourPlansHonorIntervalsAndRejectUnsupportedRequests() throws {
        let metric = try #require(ContourPlan("add 20 m contours with each fifth line emphasized"))
        #expect(metric.indexInterval == 100 && metric.frequency == 5 && !metric.feet)
        let feet = try #require(ContourPlan("generate 10 ft contours with every 4th emphasized"))
        #expect(feet.feet && feet.indexInterval == 40)
        #expect(ContourPlan("add 0 m contours") == nil)
        #expect(ContourPlan("add 10 m or 20 m contours") == nil)
        #expect(ContourPlan("add 20 m contours with every 0th emphasized") == nil)
        #expect(ContourPlan("make index contours") == nil)
    }

    @Test func stoppedAndEmptyContoursNeverPublishAndShadingKeepsTheOriginalSurface() async throws {
        let document = MapDocument()
        defer { document.close() }
        let source = try addElevation(to: document)
        let engine = document.engine
        let before = engine.revision()
        let stage = TerrainVectorRecipeRun()
        let plan = try #require(ContourPlan("add 20 m contours with each fifth line emphasized"))
        let recipe = TerrainVectorRecipe.contours(plan.options(source))
        let task = try #require(stage.run(recipe, in: document))
        stage.discard()
        await task.value
        #expect(stage.featureCount == nil && engine.revision() == before)
        await stage.run(contours(source, interval: 1000), in: document)?.value
        #expect(stage.featureCount == nil || stage.featureCount == 0)
        stage.discard()
        #expect(engine.revision() == before)
        await stage.run(recipe, in: document)?.value
        let count = try #require(stage.featureCount)
        #expect(count > 0)
        #expect(stage.add(to: document, name: "Surface contours", action: "Add contours"))
        let target = try #require(document.state.selectedLayerID)
        let check = try AgentContourReview.verify(engine, layer: target, source: source, plan: plan, count: count)
        #expect(check.contains("contours verified"))
        let old = try #require(try engine.terrainVectorLineage(layerId: target))
        #expect(try engine.applyBuiltinTerrainPreset(layerId: source, name: "classic-generalization-v1-100000"))
        #expect(try engine.terrainVectorLineage(layerId: target)?.fingerprint == old.fingerprint)
        await stage.run(recipe, in: document)?.value
        #expect(stage.featureCount == count)
        stage.discard()
        #expect(throws: (any Error).self) { _ = try AgentContourReview.evidence(source, plan: plan, engine: engine) }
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

    @Test func classKeysMatchThePublishedPolygonsAndPhysicalSource() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let source = try addElevation(to: document)
        manager.endUndoGrouping()
        let engine = document.engine
        // The editor refuses an input that the document state does not list.
        document.state.refresh(from: engine)
        let before = engine.revision()
        _ = try AgentClassReview.sourceDetail(source, engine: engine)
        for plan in [TerrainClassPlan.slope, .aspect] {
            let editor = try StudioTerrainVectors(document: document, id: source, contours: false)
            editor.draft.aspect = plan == .aspect
            editor.draft.boundaries = plan.boundaries
            if plan == .slope {
                editor.draft.boundaries = "0, 5, 15, 45"
                #expect(editor.problem != nil)
                editor.draft.boundaries = plan.boundaries
            }
            let task = try #require(editor.start(), "\(editor.problem ?? "No problem reported")")
            await task.value
            let count = try #require(editor.run.featureCount)
            #expect(count > 0)
            manager.beginUndoGrouping()
            let added = editor.add()
            manager.endUndoGrouping()
            #expect(added)
            let output = try #require(document.state.selectedLayerID)
            let ranges = plan.boundaries.components(separatedBy: ", ").compactMap(Double.init)
            let key = try AgentClassReview.verify(engine: engine, layer: output, source: source, count: count,
                                                  aspect: plan == .aspect, boundaries: ranges)
            if plan == .aspect {
                #expect(key.contains("337.5°–22.5°") && key.contains("Flat / undefined aspect"))
                #expect(key.contains("9 distinct swatches"))
            } else {
                #expect(key.contains("0°–5°") && key.contains("45°–90°"))
                #expect(key.contains("5 distinct swatches"))
            }
            #expect(throws: (any Error).self) {
                _ = try AgentClassReview.verify(engine: engine, layer: output, source: source, count: count,
                                                aspect: plan != .aspect, boundaries: ranges)
            }
            manager.undo()
            #expect(engine.listLayers().map(\.id) == [source])
        }
        #expect(engine.revision() == before + 4)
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
